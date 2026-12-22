'use strict';
const { contextBridge, ipcRenderer, webUtils } = require('electron');
const listeners = new Map();
ipcRenderer.on('progress', (_e, job, p) => listeners.get(job)?.(p));
let next = 0;
contextBridge.exposeInMainWorld('lumen', {
  run(engine, method, args, onProgress) {
    const job = ++next; if (onProgress) listeners.set(job, onProgress);
    const promise = ipcRenderer.invoke('job', { job, engine, method, args }).finally(() => listeners.delete(job));
    return { job, promise };
  },
  cancel: (job) => ipcRenderer.send('cancel', job),
  pathOf: (file) => webUtils.getPathForFile(file),
  openFiles: (multi) => ipcRenderer.invoke('open-files', multi),
  pickFolder: (current) => ipcRenderer.invoke('pick-folder', current),
  reveal: (file) => ipcRenderer.send('reveal', file),
  drag: (wav, dir) => ipcRenderer.send('drag', wav, dir),
  openFolder: (dir) => ipcRenderer.send('open-folder', dir),
  onNotice: (show) => ipcRenderer.on('notice', (_e, text) => show(text)),
  copy: (text) => ipcRenderer.send('copy', text),
  info: () => ipcRenderer.invoke('info'),
});
