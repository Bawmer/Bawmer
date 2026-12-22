// Builds lumen-gpu.exe with the Visual Studio compiler (run on Windows) and puts the Visual C++ runtime next to
// the binaries that need it, so the app also works on PCs without the redistributable.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fetchFile, unzip } from '../engine/download.js';
import { PACK } from '../engine/nvidia.js';

const here = import.meta.dirname, root = path.join(here, '..'), tmp = path.join(here, 'build'), bin = path.join(here, 'bin'), inc = path.join(tmp, 'include');
for (const d of [bin, inc]) fs.mkdirSync(d, { recursive: true });
const ort = PACK.parts[0]; if (!fs.existsSync(path.join(tmp, ort.file))) await fetchFile(tmp, ort, fetch, null, () => {});
await unzip(path.join(tmp, ort.file), inc, (n) => n.startsWith('buildTransitive/native/include/') && n.endsWith('.h'));

const vswhere = path.join(process.env['ProgramFiles(x86)'], 'Microsoft Visual Studio', 'Installer', 'vswhere.exe');
const vs = execFileSync(vswhere, ['-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath'], { encoding: 'utf8' }).trim();
const cmd = path.join(tmp, 'build.cmd');
fs.writeFileSync(cmd, `@call "${path.join(vs, 'VC', 'Auxiliary', 'Build', 'vcvars64.bat')}" || exit /b 1\r\ncl /nologo /O2 /EHsc /MT /W4 /std:c++17 /I"${inc}" "${path.join(here, 'lumen-gpu.cpp')}" /Fo"${tmp}\\\\" /Fe"${path.join(bin, 'lumen-gpu.exe')}" || exit /b 1\r\n`);
execFileSync('cmd.exe', ['/d', '/c', cmd], { stdio: 'inherit' });

const redist = path.join(vs, 'VC', 'Redist', 'MSVC'), version = fs.readdirSync(redist).filter((d) => /^\d+\.\d+\.\d+$/.test(d) && fs.existsSync(path.join(redist, d, 'x64'))).sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).pop();
const x64 = path.join(redist, version, 'x64'), crt = path.join(x64, fs.readdirSync(x64).find((d) => /^Microsoft\.VC\d+\.CRT$/.test(d)));
const cpu = path.join(root, 'node_modules', 'onnxruntime-node', 'bin', 'napi-v6', 'win32', 'x64');
for (const f of fs.readdirSync(crt)) if (/^(msvcp140(_1|_atomic_wait)?|vcruntime140(_1)?)\.dll$/i.test(f)) for (const d of [bin, cpu]) fs.copyFileSync(path.join(crt, f), path.join(d, f));
console.log('Built', fs.readdirSync(bin).join(', '), 'with Visual C++ runtime', version);
