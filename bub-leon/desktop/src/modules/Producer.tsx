import { useEffect, useMemo, useState } from 'react'
import { api, Result, StatusBadge } from '../api'

const EXAMPLES = [
  'Create a dark melodic techno track at 128 BPM in F minor.',
  'Produce a festival-ready progressive house track with emotional chords and a powerful drop.',
  'Build an Afro House arrangement using my personal sample library.',
  'Create a cinematic trance track at 138 BPM.',
]
const COMMANDS = ['Make the bassline more aggressive.', 'Extend the second drop by 16 bars.',
  'Replace the kick with a deeper, punchier sample.', 'Lower the kick by 2 dB.', 'Play the second drop.',
  'Loop bars 33 to 49.', 'Stop playback.']

type Props = { status: any; events: any[]; onChange: () => void }

export default function Producer({ status, events, onChange }: Props) {
  const [prompt, setPrompt] = useState(EXAMPLES[0])
  const [opts, setOpts] = useState({ bpm: '', key: '', genre: '', minutes: '', seed: '', mode: 'detailed',
    use_sample_library: false, render_preview: true })
  const [jobId, setJobId] = useState<string | null>(null)
  const [job, setJob] = useState<any>(null)
  const [cmd, setCmd] = useState('')
  const [history, setHistory] = useState<{ text: string; result: Result }[]>([])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    const ev = events.find((e) => e.type === 'job' && e.job.id === jobId)
    if (ev) setJob(ev.job)
  }, [events, jobId])

  useEffect(() => {   // poll as a fallback in case the WebSocket missed an event
    if (!jobId || job?.status && job.status !== 'running') return
    const t = window.setInterval(async () => {
      const r = await api.tool('get_job', { job_id: jobId })
      if (r.job) setJob(r.job)
    }, 1000)
    return () => window.clearInterval(t)
  }, [jobId, job?.status])

  useEffect(() => { if (job && job.status !== 'running') onChange() }, [job?.status])  // eslint-disable-line

  async function generate() {
    setError(null)
    const args: Record<string, unknown> = { prompt, mode: opts.mode, render_preview: opts.render_preview,
      background: true }
    if (opts.use_sample_library) args.use_sample_library = true
    for (const k of ['bpm', 'minutes', 'seed'] as const) if (opts[k]) args[k] = Number(opts[k])
    for (const k of ['key', 'genre'] as const) if (opts[k]) args[k] = opts[k]
    const r = await api.tool('generate_full_song', args)
    if (r.status === 'started') { setJobId(r.job.id); setJob(r.job) } else setError(r.message ?? JSON.stringify(r))
  }

  async function runCommand(text: string) {
    if (!text.trim()) return
    setBusy(true)
    try {
      const r = await api.post('/api/command', { text })
      setHistory((h) => [{ text, result: r }, ...h].slice(0, 30))
      if (r.status === 'plan') setPrompt(text)
      onChange()
    } catch (e: any) { setError(e.message) } finally { setBusy(false); setCmd('') }
  }

  const result = job?.status === 'done' ? job.result : null
  const steps = useMemo(() => Array.from({ length: job?.total_steps ?? 16 }, (_, i) => i), [job?.total_steps])

  return (
    <div className="grid two">
      <div className="panel hero">
        <h2>AI Producer</h2>
        <p className="muted">One request. One finished song. Full creative control — every part arrives as editable
          MIDI for Cubase.</p>
        <textarea value={prompt} onChange={(e) => setPrompt(e.target.value)} rows={3} maxLength={2000} />
        <div className="chips">{EXAMPLES.map((x) => <button key={x} className="chip" onClick={() => setPrompt(x)}>{x}</button>)}</div>
        <div className="form-row">
          <label>BPM<input value={opts.bpm} onChange={(e) => setOpts({ ...opts, bpm: e.target.value })} placeholder="auto" /></label>
          <label>Key<input value={opts.key} onChange={(e) => setOpts({ ...opts, key: e.target.value })} placeholder="auto" /></label>
          <label>Genre<input value={opts.genre} onChange={(e) => setOpts({ ...opts, genre: e.target.value })} placeholder="from prompt" /></label>
          <label>Minutes<input value={opts.minutes} onChange={(e) => setOpts({ ...opts, minutes: e.target.value })} placeholder="auto" /></label>
          <label>Seed<input value={opts.seed} onChange={(e) => setOpts({ ...opts, seed: e.target.value })} placeholder="random" /></label>
          <label>Mode<select value={opts.mode} onChange={(e) => setOpts({ ...opts, mode: e.target.value })}>
            <option value="detailed">Detailed professional</option><option value="fast">Fast</option></select></label>
        </div>
        <div className="form-row">
          <label className="check"><input type="checkbox" checked={opts.use_sample_library}
            onChange={(e) => setOpts({ ...opts, use_sample_library: e.target.checked })} /> Use my sample library</label>
          <label className="check"><input type="checkbox" checked={opts.render_preview}
            onChange={(e) => setOpts({ ...opts, render_preview: e.target.checked })} /> Render sketch preview</label>
        </div>
        <button className="generate" disabled={job?.status === 'running'} onClick={generate}>
          {job?.status === 'running' ? 'GENERATING…' : 'GENERATE FULL SONG'}
        </button>
        {error && <div className="alert">{error}</div>}

        {job && (
          <div className="job">
            <div className="job-head">
              <StatusBadge status={job.status} />
              <span>{job.step_name} {job.detail && <em className="muted">— {job.detail}</em>}</span>
              {job.status === 'running' && <button className="ghost" onClick={() => api.tool('cancel_job', { job_id: job.id })}>Cancel</button>}
            </div>
            <div className="progress"><div style={{ width: `${Math.round(job.progress * 100)}%` }} /></div>
            <ol className="steps">{steps.map((i) => <li key={i} className={i < job.step ? 'done' : i === job.step ? 'now' : ''} />)}</ol>
            {job.error && <div className="alert">{job.error}</div>}
          </div>
        )}
        {result && <GenerationResult r={result} />}
      </div>

      <div className="panel">
        <h3>Command</h3>
        <p className="muted small">Built-in deterministic interpreter (offline). Open-ended creative requests work best
          from Codex or Claude Code via MCP — they drive the same project.</p>
        <form onSubmit={(e) => { e.preventDefault(); runCommand(cmd) }} className="cmd">
          <input value={cmd} onChange={(e) => setCmd(e.target.value)} placeholder="e.g. Make the bassline more aggressive" />
          <button disabled={busy}>Run</button>
        </form>
        <div className="chips">{COMMANDS.map((c) => <button key={c} className="chip" onClick={() => runCommand(c)}>{c}</button>)}</div>
        <div className="history">
          {history.map((h, i) => (
            <div key={i} className="hist">
              <div className="hist-q">› {h.text}</div>
              <div className="hist-a"><StatusBadge status={h.result.status ?? 'error'} /> {h.result.summary ?? ''}
                <div className="muted small">{h.result.result?.message ?? h.result.message ?? ''}</div>
              </div>
            </div>
          ))}
          {!history.length && <div className="muted small">Command history appears here. Every result shows whether
            Cubase confirmed it (verified), a file needs importing (indirect) or Cubase has no interface for it (unsupported).</div>}
        </div>
        {status?.project && <ProjectSummary p={status.project} />}
      </div>
    </div>
  )
}

function GenerationResult({ r }: { r: any }) {
  return (
    <div className="result">
      <h3>Project ready <StatusBadge status={r.status} /></h3>
      <p className="muted">{r.message}</p>
      <div className="files">
        <a href={api.fileUrl(r.midi.full)} download>⬇ Full MIDI file</a>
        <a href={api.fileUrl(r.report)} target="_blank" rel="noreferrer">📄 Production report</a>
      </div>
      {r.preview && <audio controls src={api.fileUrl(r.preview)} className="audio" />}
      {r.preview && <div className="muted small">Sketch preview with BUB LEON's built-in synth — not the Cubase instruments.</div>}
      <h4>Verification</h4>
      <ul className="checks">{r.verification.map((c: any) => <li key={c.check} className={c.ok ? 'ok' : 'bad'}>{c.ok ? '✔' : '✘'} {c.check}: {c.detail}</li>)}</ul>
      {r.host_verification && <p className="small"><StatusBadge status={r.host_verification.status} /> {r.host_verification.message}</p>}
      <h4>Bring it into Cubase</h4>
      <ol className="small">{r.next_steps.map((s: string) => <li key={s}>{s}</li>)}</ol>
      <div className="muted small">Folder: {r.folder}</div>
    </div>
  )
}

function ProjectSummary({ p }: { p: any }) {
  return (
    <div className="summary">
      <h3>Current project</h3>
      <table className="table">
        <thead><tr><th>Track</th><th>Notes</th><th>Instrument</th><th>Fader</th></tr></thead>
        <tbody>{p.tracks.map((t: any) => (
          <tr key={t.role}><td><span className="swatch" style={{ background: t.color }} />{t.name}</td><td>{t.notes}</td>
            <td className="small">{t.instrument?.instrument}<div className="muted">{t.instrument?.preset_hint}</div></td>
            <td>{t.mix?.volume_db?.toFixed?.(1)} dB</td></tr>))}</tbody>
      </table>
    </div>
  )
}
