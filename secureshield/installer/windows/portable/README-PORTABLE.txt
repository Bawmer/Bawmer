SecureShield portable (Windows 10/11 x64)

  Start-SecureShield.cmd   starts protection and the dashboard (asks for admin rights)
  Stop-SecureShield.cmd    stops it and removes VPN/DNS/firewall changes

Nothing is installed: no Windows service, no Start-menu entries. Settings, quarantine
and signatures are kept in the "data" folder next to these files.

Differences from the installer:
  * protection runs only while the engine window is open (not after a reboot);
  * the browser extension's native host is not registered (install the extension
    from the "extensions" folder by hand if you want it);
  * Windows SmartScreen may warn, because the files are not Authenticode-signed yet.

Security: the engine runs with administrator rights from this folder. Keep the
folder where only administrators can write (for example C:\SecureShield created
by an administrator), not in Downloads or on a shared drive: any program running
as you could otherwise swap ssd.exe or wintun.dll before the next start. The
installer avoids this by installing to Program Files.
