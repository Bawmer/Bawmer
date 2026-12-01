import { useEffect, useState } from 'react'
import { api, Result, StatusBadge } from '../api'

type Props = { status: any; onChange: () => void }

export default function Arrangement({ status, onChange }: Props) {
  const p = status?.project
  const [notes, setNotes] = useState<any>(null)
  const [last, setLast] = useState<Result | null>(null)
  const [zoom, setZoom] = useState(6)

  useEffect(() => { if (p) api.get('/api/project/notes').then(setNotes) }, [p?.version])  // eslint-disable-line

  if (!p) return <div className="panel empty">No project loaded. Generate one in the AI Producer.</div>
  const total = p.total_bars
  const width = total * zoom
  const bpb = notes?.beats_per_bar ?? 4

  async function act(tool: string, args: Record<string, unknown>) {
    const r = await api.tool(tool, args)
    setLast(r)
    onChange()
  }

  return (
    <div className="panel">
      <div className="row between">
        <h2>Arrangement Studio</h2>
        <div className="row gap">
          <span className="pill">{p.bpm} BPM</span><span className="pill">{p.key}</span>
          <span className="pill">{p.time_signature.join('/')}</span>
          <span className="pill">{total} bars · {(p.duration_s / 60).toFixed(1)} min</span>
          <label className="small">Zoom <input type="range" min={3} max={16} value={zoom} onChange={(e) => setZoom(+e.target.value)} /></label>
        </div>
      </div>
      <div className="timeline-wrap">
        <div className="timeline" style={{ width: width + 160 }}>
          <div className="ruler" style={{ marginLeft: 160 }}>
            {Array.from({ length: Math.ceil(total / 8) }, (_, i) => (
              <span key={i} style={{ left: i * 8 * zoom }}>{i * 8 + 1}</span>))}
          </div>
          <div className="lane sections">
            <div className="lane-label">Sections</div>
            <div className="lane-body" style={{ width }}>
              {p.sections.map((s: any) => (
                <div key={s.name + s.start_bar} className="section" title={`${s.name}: bar ${s.start_bar}, ${s.bars} bars`}
                  style={{ left: (s.start_bar - 1) * zoom, width: s.bars * zoom - 2, background: s.color }}>
                  <span>{s.name}</span>
                </div>))}
            </div>
          </div>
          {notes && Object.entries(notes.tracks).map(([role, t]: [string, any]) => (
            <Lane key={role} name={t.name} color={t.color} notes={t.notes} activity={notes.activity[role]} zoom={zoom}
              bpb={bpb} total={total} />
          ))}
        </div>
      </div>
      <h3>Sections</h3>
      <table className="table">
        <thead><tr><th>Bar</th><th>Section</th><th>Bars</th><th>Energy</th><th /></tr></thead>
        <tbody>{p.sections.map((s: any, i: number) => {
          const occ = p.sections.slice(0, i + 1).filter((x: any) => x.kind === s.kind).length
          return (
            <tr key={i}><td>{s.start_bar}</td><td><span className="swatch" style={{ background: s.color }} />{s.name}</td>
              <td>{s.bars}</td><td><div className="energy"><div style={{ width: `${s.energy * 100}%` }} /></div></td>
              <td className="row gap">
                <button className="ghost" onClick={() => act('transport_play', { section: s.kind, occurrence: occ })}>▶ Play</button>
                <button className="ghost" onClick={() => act('edit_arrangement', { section: s.kind, occurrence: occ, bars: 8 })}>+8</button>
                <button className="ghost" onClick={() => act('edit_arrangement', { section: s.kind, occurrence: occ, bars: -8 })} disabled={s.bars <= 8}>−8</button>
              </td></tr>)
        })}</tbody>
      </table>
      {last && <div className="result small"><StatusBadge status={last.status} /> {last.message}</div>}
    </div>
  )
}

function Lane({ name, color, notes, activity, zoom, bpb, total }: { name: string; color: string; notes: number[][];
  activity?: number[]; zoom: number; bpb: number; total: number }) {
  // Per-bar note density, drawn as a mini piano-roll strip.
  const density = new Array(total).fill(0)
  for (const n of notes) { const b = Math.floor(n[1] / bpb); if (b >= 0 && b < total) density[b]++ }
  const max = Math.max(1, ...density)
  return (
    <div className="lane">
      <div className="lane-label"><span className="swatch" style={{ background: color }} />{name}</div>
      <div className="lane-body" style={{ width: total * zoom }}>
        {density.map((d, b) => d > 0 && (
          <div key={b} className="cell" style={{ left: b * zoom, width: zoom - 1, opacity: 0.25 + 0.75 * (d / max),
            background: color, height: `${30 + 60 * (activity?.[b] ?? 1)}%` }} />))}
      </div>
    </div>
  )
}
