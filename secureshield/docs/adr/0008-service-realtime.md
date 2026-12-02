# ADR-0008 — Service, real-time protection and the minifilter split

- Status: Accepted (Phase 2)
- Date: 2026-12-02
- Crates: `ss-service` (`ssd`), `ss-platform`, `ss-ipc`

## Decision
1. **One service process** (`ssd`, Windows service `SecureShield`, LocalSystem, auto-start,
   restart-on-failure) hosts the agent. Its threads:
   - real-time watcher;
   - maintenance: scheduled scans every 30 s, updates every N h, and a status snapshot;
   - control channel.

   Two `Agent` instances (two DB connections) keep a long scheduled scan from blocking
   real-time scanning. Release builds use `panic = "abort"`, so any thread panic restarts
   the service through the SCM recovery actions instead of silently losing protection.
2. **Real-time protection is user-mode post-write detection for now.**
   - `notify` (ReadDirectoryChangesW on Windows, inotify on Linux) watches every user's
     Downloads, Desktop, Documents, Temp and Startup folders, plus the system Temp.
   - Events are debounced (750 ms), then files are opened through `SecureFile` (no links,
     junctions or redirected parents) and scanned.
   - Malicious files are quarantined through the same handle. Locked or still-growing files
     are retried every 2 s, up to 20 times.
   - The pending queue is capped at 100 000 paths.
3. **The kernel minifilter moves to Phase 2b.** Pre-create/pre-execute blocking needs a
   filesystem minifilter, and a driver can only be load-tested on a Windows machine in
   test-signing mode. Neither this development container nor GitHub's hosted runners
   provide that, and a driver defect means a bug check on customer machines (R-08).
   Phase 2b needs a dedicated test VM, the WDK build, and Driver Verifier runs. The service
   is structured so the minifilter's communication port becomes another event source.
4. **Control channel** (`ss-platform::ipc`, `ss-ipc`).
   - Windows: named pipe with DACL `D:P(A;;GA;;;SY)(A;;GA;;;BA)`. Elevation is required,
     because an unelevated admin's token has Administrators as deny-only.
     `FILE_FLAG_FIRST_PIPE_INSTANCE` refuses to start if another process squatted the
     name, and `PIPE_REJECT_REMOTE_CLIENTS` blocks network clients.
   - Unix: 0600 socket in the data directory; a live socket is never taken over.
   - Protocol: one newline-delimited JSON request per connection, capped at 256 KiB.
     Commands: status, pause (1–1440 min, automatic re-arm), resume, reload, update,
     scan-now.
5. **Scheduled scans** are stored in the database (migration 0003) and evaluated in the
   machine's local time zone with `jiff` (DST-aware). Missed runs are caught up once. A
   weekly Sunday 12:00 quick scan is preset on first install.

## Consequences
- **Gap: protection is not blocking.** A file can run between write and scan (≈1 s), so
  ransomware launched from a watched folder could start before quarantine. Until 2b,
  Defender stays recommended and the README says so (R-24).
- **Gap: events can be lost.** RDCW buffers can overflow under heavy I/O, so events may be
  missed; scheduled scans are the backstop (R-25).
- **Verified in CI on `windows-2022`:** the service installs, auto-starts and quarantines a
  marker file dropped into the runner's Downloads folder; pause and resume work over the
  protected pipe.
