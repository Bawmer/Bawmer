import { useEffect, useState } from 'react'
import { api, fmt, Result, StatusBadge } from '../api'

type Props = { connected: boolean; meters: any }

export default function Mixer({ connected, meters }: Props) {
  const [state, setState] = useState<Result | null>(null)
  const [results, setResults] = useState<Record<string, Result>>({})
  const [initial, setInitial] = useState<Result | null>(null)

  async function load() { setState(await api.tool('get_mixer_state')) }
  useEffect(() => { load(); const t = window.setInterval(load, 2000); return () => window.clearInterval(t) }, [])

  async function op(name: string, tool: string, args: Record<string, unknown>) {
    const r = await api.tool(tool, args)
    setResults((x) => ({ ...x, [name]: r }))
    load()
  }

  if (!connected || state?.status === 'not_connected') {
    return (
      <div className="panel">
        <h2>AI Mixer</h2>
        <div className="alert info">
          <strong>Cubase is not connected.</strong> BUB LEON never shows mixer values Cubase has not reported.
          <ol className="small">
            <li>Create two loopMIDI ports: <code>BUB LEON Bridge In</code> and <code>BUB LEON Bridge Out</code>.</li>
            <li>Run <code>bubleon install-midi-remote</code>, then in Cubase: Studio › MIDI Remote Manager › Reload Scripts.</li>
            <li>Add the surface <em>BubLeon – Bridge</em> and keep the project open.</li>
          </ol>
          {state?.message && <div className="muted small">{state.message}</div>}
        </div>
      </div>
    )
  }
  const chans: any[] = state?.confirmed?.channels ?? []
  return (
    <div className="panel">
      <div className="row between">
        <h2>AI Mixer</h2>
        <div className="row gap">
          <button onClick={async () => setInitial(await api.tool('apply_initial_mix'))}>Apply initial mix</button>
          <button className="ghost" onClick={load}>Refresh</button>
        </div>
      </div>
      <p className="muted small">Fader values are Cubase's own displayed values (read back). A change is only shown as
        verified when Cubase reports the requested value.</p>
      {initial && <div className="result small"><StatusBadge status={initial.status} /> {initial.applied}/{initial.total} applied and verified</div>}
      <div className="strips">
        {chans.map((c) => <Strip key={c.index} c={c} result={results[c.name]} onOp={op} />)}
        <div className="strip master">
          <div className="strip-name">Stereo Out</div>
          <Meter value={meters?.m} label="M" />
          <Meter value={meters?.s} label="S" />
          <div className="small">TP {fmt(meters?.tp, 1)}</div>
          <div className="muted small">{meters ? 'Link plugin' : 'insert BUB LEON Link for meters'}</div>
          {(state?.confirmed?.outputs ?? []).map((o: any) => <div key={o.index} className="small">{o.name}: {o.volume_display} dB</div>)}
        </div>
      </div>
    </div>
  )
}

function Strip({ c, result, onOp }: { c: any; result?: Result; onOp: (n: string, t: string, a: Record<string, unknown>) => void }) {
  const [vol, setVol] = useState<number>(c.volume_db ?? -60)
  const [pan, setPan] = useState<number>(c.pan ?? 0)
  useEffect(() => { if (c.volume_db !== null) setVol(c.volume_db) }, [c.volume_db])
  useEffect(() => { if (c.pan !== null) setPan(c.pan) }, [c.pan])
  return (
    <div className={`strip ${c.selected ? 'selected' : ''}`}>
      <div className="strip-name" title={c.name}>{c.name}</div>
      <div className="small">{c.volume_display ?? '—'} dB</div>
      {c.intended_volume_db !== undefined && (
        <div className={`small ${Math.abs(c.discrepancy_db ?? 0) > 0.1 ? 'warn' : 'muted'}`}>
          plan {c.intended_volume_db.toFixed(1)} {c.discrepancy_db !== undefined && `(${c.discrepancy_db > 0 ? '+' : ''}${c.discrepancy_db})`}
        </div>)}
      <input className="fader" type="range" min={-60} max={6} step={0.1} value={vol}
        onChange={(e) => setVol(+e.target.value)}
        onMouseUp={() => onOp(c.name, 'set_track_volume', { track: c.name, db: vol })}
        onKeyUp={() => onOp(c.name, 'set_track_volume', { track: c.name, db: vol })} />
      <input type="range" min={-100} max={100} value={pan} onChange={(e) => setPan(+e.target.value)}
        onMouseUp={() => onOp(c.name, 'set_track_pan', { track: c.name, pan })} />
      <div className="small">pan {c.pan_display ?? '—'}</div>
      <div className="row gap">
        <button className={`ms ${c.mute ? 'on mute' : ''}`} onClick={() => onOp(c.name, 'mute_track', { tracks: [c.name], state: !c.mute })}>M</button>
        <button className={`ms ${c.solo ? 'on solo' : ''}`} onClick={() => onOp(c.name, 'solo_track', { tracks: [c.name], state: !c.solo })}>S</button>
      </div>
      {result && <div className="small" title={result.message}><StatusBadge status={result.status} /></div>}
    </div>
  )
}

export function Meter({ value, label }: { value?: number; label: string }) {
  const pct = value === undefined || value <= -60 ? 0 : Math.min(100, ((value + 60) / 60) * 100)
  return (
    <div className="meter"><div className="meter-fill" style={{ height: `${pct}%` }} /><span>{label}</span></div>
  )
}
