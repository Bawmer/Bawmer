import { useEffect, useState } from 'react'
import { api, getToken, setToken } from '../api'

type Props = { status: any; onChange: () => void }

export default function Settings({ status, onChange }: Props) {
  const [settings, setSettings] = useState<any>(null)
  const [caps, setCaps] = useState<any>(null)
  const [log, setLog] = useState<any>(null)
  const [folder, setFolder] = useState('')
  const [reveal, setReveal] = useState(false)
  const [tok, setTok] = useState(getToken())
  const [msg, setMsg] = useState<string | null>(null)

  async function load() {
    try {
      setSettings(await api.get('/api/settings'))
      setCaps(await api.get('/api/capabilities'))
      setLog(await api.get('/api/log?n=50'))
    } catch (e: any) { setMsg(e.message) }
  }
  useEffect(() => { load() }, [])

  async function grant(kind: string) {
    try { await api.post('/api/permissions/grant', { folder, kind }); setFolder(''); load(); onChange() } catch (e: any) { setMsg(e.message) }
  }
  async function revoke(f: string, kind: string) { await api.post('/api/permissions/revoke', { folder: f, kind }); load() }

  const s = settings?.settings
  const url = settings?.mcp_url ?? 'http://127.0.0.1:47800/mcp'
  const shownToken = reveal ? getToken() : '•'.repeat(12)

  return (
    <div className="grid two">
      <div className="panel">
        <h2>Settings</h2>
        {msg && <div className="alert">{msg}</div>}
        <h3>Cubase connection</h3>
        <table className="table small"><tbody>
          <tr><td>MIDI Remote bridge</td><td>{status?.host?.midi_remote?.online ? 'online' : 'offline'} {status?.bridge_error && <div className="muted">{status.bridge_error}</div>}</td></tr>
          <tr><td>Script version</td><td>{status?.host?.midi_remote?.script_version ?? '—'}</td></tr>
          <tr><td>Ports (backend → Cubase / Cubase → backend)</td><td>{s?.midi_out_port} / {s?.midi_in_port}</td></tr>
          <tr><td>MIDI ports found</td><td>{settings?.midi_ports?.error ?? [...(settings?.midi_ports?.inputs ?? []), ...(settings?.midi_ports?.outputs ?? [])].join(', ')}</td></tr>
          <tr><td>Link plugin</td><td>{status?.host?.plugin?.online ? 'online' : 'offline'} (UDP {s?.plugin_udp_port})</td></tr>
        </tbody></table>

        <h3>MCP — Codex &amp; Claude Code</h3>
        <p className="muted small">Both clients connect to the same endpoint and share one project state.</p>
        <pre className="code">{`# Codex: ~/.codex/config.toml
[mcp_servers.bubleon]
url = "${url}"
bearer_token_env_var = "BUBLEON_TOKEN"

# Claude Code
claude mcp add --transport http bubleon ${url} \\
  --header "Authorization: Bearer $BUBLEON_TOKEN"`}</pre>
        <div className="row gap small">
          <span>BUBLEON_TOKEN = <code>{shownToken}</code></span>
          <button className="ghost" onClick={() => setReveal(!reveal)}>{reveal ? 'Hide' : 'Reveal'}</button>
          <span className="muted">file: {settings?.token_file}</span>
        </div>
        <form className="cmd" onSubmit={(e) => { e.preventDefault(); setToken(tok); load(); onChange() }}>
          <input value={tok} onChange={(e) => setTok(e.target.value)} placeholder="API token (only needed in dev mode)" type="password" />
          <button>Use token</button>
        </form>

        <h3>Permissions</h3>
        <p className="muted small">AI clients can only read folders you grant here. Sample folders are read-only.</p>
        <div className="cmd">
          <input value={folder} onChange={(e) => setFolder(e.target.value)} placeholder="Folder path" />
          <button onClick={() => grant('samples')} disabled={!folder}>Grant as sample folder</button>
          <button className="ghost" onClick={() => grant('read')} disabled={!folder}>Grant read (references / mixdowns)</button>
        </div>
        {(s?.sample_roots ?? []).map((f: string) => <div key={f} className="small row between"><span>🎵 {f}</span><button className="ghost" onClick={() => revoke(f, 'samples')}>Revoke</button></div>)}
        {(s?.allowed_read_roots ?? []).map((f: string) => <div key={f} className="small row between"><span>📁 {f}</span><button className="ghost" onClick={() => revoke(f, 'read')}>Revoke</button></div>)}
        <div className="small muted">Workspace (projects, backups): {s?.workspace}</div>
        <div className="row gap"><button className="ghost" onClick={async () => setMsg(`Backup: ${(await api.post('/api/backup')).backup}`)}>Back up current project</button></div>

        <h3>Diagnostics</h3>
        {log?.unfinished?.length > 0 && <div className="alert">Unfinished operations from a previous session: {log.unfinished.map((u: any) => u.op).join(', ')}</div>}
        <div className="log">{(log?.entries ?? []).slice().reverse().map((e: any, i: number) => (
          <div key={i} className="small mono">{new Date(e.ts * 1000).toLocaleTimeString()} {e.op} {e.phase} {e.status ?? ''} {e.error ?? ''}</div>))}</div>
      </div>
      <div className="panel">
        <h2>Capability matrix</h2>
        <p className="muted small">What BUB LEON can do in Cubase and how. Nothing marked unsupported is simulated.</p>
        <table className="table small caps"><thead><tr><th>Operation</th><th>Status</th><th>Now</th><th>Method</th></tr></thead>
          <tbody>{(caps?.capabilities ?? []).map((c: any) => (
            <tr key={c.operation} title={c.notes}><td>{c.operation}</td><td><span className={`cap cap-${c.status}`}>{c.status}</span>
              {c.verified_on_host && <span className="cap cap-verified">host-verified</span>}</td>
              <td>{c.available_now ? '●' : '○'}</td><td>{c.method}<div className="muted">{c.notes}</div></td></tr>))}</tbody></table>
      </div>
    </div>
  )
}
