import { useState } from 'react'
import { api, fmt, Result, StatusBadge } from '../api'

const BANDS = ['sub', 'bass', 'low_mid', 'mid', 'upper_mid', 'presence', 'high']
const BAND_LABEL: Record<string, string> = { sub: 'Sub 20–60', bass: 'Bass 60–250', low_mid: 'Low mid 250–500',
  mid: 'Mid 0.5–2k', upper_mid: 'Upper mid 2–5k', presence: 'Presence 5–8k', high: 'High 8–20k' }

type Props = { status: any; meters: any }

export default function Analyzer({ meters }: Props) {
  const [path, setPath] = useState('')
  const [reference, setReference] = useState('')
  const [busy, setBusy] = useState(false)
  const [out, setOut] = useState<Result | null>(null)
  const [chosen, setChosen] = useState<string[]>([])
  const [applied, setApplied] = useState<Result | null>(null)

  async function analyze() {
    setBusy(true); setApplied(null)
    try {
      const args: Record<string, unknown> = { path }
      if (reference) args.reference_path = reference
      setOut(await api.tool('analyze_mix', args))
    } finally { setBusy(false) }
  }
  async function capture() {
    setBusy(true)
    try { setOut(await api.tool('export_mixdown', {})) } finally { setBusy(false) }
  }
  async function apply(dry: boolean) {
    if (!dry && !window.confirm(`Apply ${chosen.length} correction(s) to the Cubase project?`)) return
    setApplied(await api.tool('apply_mix_corrections', { recommendation_ids: chosen, confirm: !dry, dry_run: dry }))
  }

  const rep = out?.report ?? out?.analysis?.report
  return (
    <div className="grid two">
      <div className="panel">
        <h2>Mix Analyzer</h2>
        <h3>Live (BUB LEON Link on Stereo Out)</h3>
        {meters ? (
          <div className="live">
            <Big label="Momentary" v={meters.m} unit="LUFS" />
            <Big label="Short-term" v={meters.s} unit="LUFS" />
            <Big label="Integrated" v={meters.i} unit="LUFS" accent />
            <Big label="True peak" v={meters.tp} unit="dBTP" warn={meters.tp > -1} />
            <Big label="LRA" v={meters.lra} unit="LU" />
            <Big label="Correlation" v={meters.corr} unit="" digits={2} warn={meters.corr < 0} />
            <div className="bands">{(meters.bands ?? []).map((b: number, i: number) => (
              <div key={i} className="band"><div style={{ height: `${Math.max(0, Math.min(100, (b + 70) / 70 * 100))}%` }} /><span>{BANDS[i]}</span></div>))}</div>
          </div>
        ) : <div className="muted small">Insert the <strong>BUB LEON Link</strong> VST3 on the Stereo Out to see live
          meters here. No values are shown without it.</div>}

        <h3>Offline analysis</h3>
        <p className="muted small">Bounce with File › Export › Audio Mixdown into a granted folder (or the project's
          captures folder), or capture automatically with the Link plugin.</p>
        <input value={path} onChange={(e) => setPath(e.target.value)} placeholder="Path to mixdown WAV/AIFF/FLAC" />
        <input value={reference} onChange={(e) => setReference(e.target.value)} placeholder="Optional reference track path" />
        <div className="row gap">
          <button onClick={analyze} disabled={!path || busy}>{busy ? 'Analysing…' : 'Analyse file'}</button>
          <button className="ghost" onClick={capture} disabled={busy}>Capture master &amp; analyse</button>
        </div>
        {out && out.status !== 'verified' && <div className="alert"><StatusBadge status={out.status} /> {out.message}</div>}
        {rep && <Metrics rep={rep} />}
      </div>
      <div className="panel">
        {rep ? (<>
          <h3>Spectrum</h3>
          <Spectrum data={rep.spectrum} />
          <h3>Frequency balance {rep.reference_name && <span className="muted small">vs {rep.reference_name}</span>}</h3>
          {rep.reference_note && <p className="muted small">{rep.reference_note}</p>}
          <table className="table small"><tbody>{BANDS.map((b) => (
            <tr key={b}><td>{BAND_LABEL[b]}</td><td>{rep.band_energy_pct[b].toFixed(1)}%</td>
              <td><div className="energy"><div style={{ width: `${Math.min(100, rep.band_energy_pct[b] * 2)}%` }} /></div></td></tr>))}</tbody></table>
          <h3>Assessment</h3>
          <p>{rep.assessment}</p>
          <ul className="small">{rep.findings.map((f: string) => <li key={f}>{f}</li>)}</ul>
          <h3>Recommendations</h3>
          {rep.recommendations.map((r: any) => (
            <label key={r.id} className={`rec sev-${r.severity}`}>
              <input type="checkbox" checked={chosen.includes(r.id)}
                onChange={(e) => setChosen((c) => e.target.checked ? [...c, r.id] : c.filter((x) => x !== r.id))} />
              <div><strong>{r.issue}</strong> <span className="muted small">({r.severity})</span>
                <div className="small">{r.action}</div>
                <div className="muted small">{r.rationale}{r.operations.length ? '' : ' · advisory (no automatable host action)'}</div></div>
            </label>))}
          <div className="row gap">
            <button className="ghost" disabled={!chosen.length} onClick={() => apply(true)}>Dry run</button>
            <button disabled={!chosen.length} onClick={() => apply(false)}>Apply approved corrections</button>
          </div>
          {applied && (
            <div className="result small"><StatusBadge status={applied.status} /> {applied.next}
              {(applied.results ?? []).map((x: any, i: number) => <div key={i}><StatusBadge status={x.status} /> {x.message}</div>)}
            </div>)}
        </>) : <div className="empty">Analysis results appear here.</div>}
      </div>
    </div>
  )
}

function Big({ label, v, unit, accent, warn, digits = 1 }: { label: string; v: number; unit: string; accent?: boolean;
  warn?: boolean; digits?: number }) {
  return <div className={`big ${accent ? 'accent' : ''} ${warn ? 'warn' : ''}`}><span>{label}</span><b>{fmt(v, digits)}</b><em>{unit}</em></div>
}

function Metrics({ rep }: { rep: any }) {
  const rows: [string, string][] = [
    ['Integrated', fmt(rep.integrated_lufs, 1, 'LUFS')], ['Short-term max', fmt(rep.short_term_max_lufs, 1, 'LUFS')],
    ['Momentary max', fmt(rep.momentary_max_lufs, 1, 'LUFS')], ['Loudness range', fmt(rep.loudness_range_lu, 1, 'LU')],
    ['True peak', fmt(rep.true_peak_dbtp, 2, 'dBTP')], ['Sample peak', fmt(rep.sample_peak_dbfs, 2, 'dBFS')],
    ['RMS', fmt(rep.rms_dbfs, 1, 'dBFS')], ['Crest factor', fmt(rep.crest_factor_db, 1, 'dB')],
    ['PLR', fmt(rep.plr_db, 1, 'dB')], ['Dynamic range (ST P95−P10)', fmt(rep.dynamic_range_db, 1, 'dB')],
    ['Correlation', `${rep.correlation} (min ${rep.correlation_min})`], ['Low-end correlation', String(rep.low_end_correlation)],
    ['Stereo width (S/M)', String(rep.stereo_width)], ['Mono fold-down loss', fmt(rep.mono_loudness_drop_lu, 2, 'LU')],
    ['Clipping events', String(rep.clip_events)], ['Transient strength', fmt(rep.transient_strength, 1, 'dB')],
  ]
  return (<>
    <table className="table small"><tbody>{rows.map(([k, v]) => <tr key={k}><td>{k}</td><td>{v}</td></tr>)}</tbody></table>
    <p className="muted small">{rep.standards}</p>
  </>)
}

function Spectrum({ data }: { data: [number, number][] }) {
  const W = 560, H = 200
  const lo = Math.log10(20), hi = Math.log10(20000)
  const maxDb = Math.max(...data.map((d) => d[1])), minDb = maxDb - 70
  const x = (f: number) => ((Math.log10(f) - lo) / (hi - lo)) * W
  const y = (db: number) => H - ((Math.max(minDb, db) - minDb) / (maxDb - minDb)) * H
  const path = data.map(([f, db], i) => `${i ? 'L' : 'M'}${x(f).toFixed(1)},${y(db).toFixed(1)}`).join(' ')
  return (
    <svg viewBox={`0 0 ${W} ${H + 18}`} className="spectrum">
      <defs><linearGradient id="sg" x1="0" x2="1"><stop offset="0" stopColor="#22e1ff" /><stop offset="1" stopColor="#9b4dff" /></linearGradient></defs>
      {[60, 250, 500, 2000, 5000, 8000].map((f) => <line key={f} x1={x(f)} x2={x(f)} y1={0} y2={H} className="grid-line" />)}
      {[100, 1000, 10000].map((f) => <text key={f} x={x(f)} y={H + 14} className="axis">{f >= 1000 ? `${f / 1000}k` : f}</text>)}
      <path d={`${path} L${W},${H} L0,${H} Z`} fill="url(#sg)" opacity={0.18} />
      <path d={path} stroke="url(#sg)" strokeWidth={2} fill="none" />
    </svg>
  )
}
