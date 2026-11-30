# Troubleshooting

## Phone connection

The unlock screen lists USB phones and why one is not ready; `--list-devices` shows
ADB's full list. Check the USB data cable, enable USB debugging, unlock the
phone, and accept its authorization prompt. Windows may need an OEM ADB driver.
Use `--device SERIAL` when more than one device is connected.

Some software installs and runs an old ADB server (ASUS GlideX is one). Transbox
restarts such a server with its own ADB, which can interrupt that program's phone
features. If the old server keeps returning, close the program that starts it.

Only USB devices and the local ADB server on port 5037 are supported. If the USB
tunnel disappears, the browser stays open without network access and Transbox
reconnects to the same phone. **Quit & save** ends the session instead. Loss of
the phone's own Internet connection affects pages but not the tunnel.

`transbox.log` in the storage directory records connection events, without
destination addresses. **Open log** in the status view opens it.

## Unlock or recovery

A wrong password does not reset storage. If the main file is damaged, try
**Use previous saved copy** with the password. After an interrupted shutdown,
follow the recovery choices; do not delete working files if you need unsaved data.
See [storage](storage.md). Reset is destructive and cannot recover a forgotten password.

## Browser proxy warning and protocol limits

The `--host-resolver-rules` warning is expected: Transbox uses that flag to avoid
desktop destination DNS lookups. Chromium's sandbox remains enabled.

The browser's SOCKS path carries TCP, not UDP. HTTP/3 is disabled and direct
WebRTC UDP is blocked. Sites requiring those transports may fail; they are not
allowed to fall back to the computer's connection. This is browser configuration,
not OS-enforced isolation. Phone Wi-Fi may be selected instead of cellular.

## Windows Firewall prompt for ADB

Transbox reaches ADB over the local loopback address and the phone over USB. It
does not need inbound network access, so the prompt for `adb.exe` can be declined.

Chromium warns before opening a site without HTTPS; choose to continue if you
trust it.

## Blank pages on Windows

Chromium's sandboxed processes need permission to read the unpacked browser.
Transbox grants it after unpacking. If `transbox.log` reports that this failed,
use a cache directory you own on an NTFS drive (`TRANSBOX_CACHE_DIR`).

## Disk space

The executable extracts its runtime on first use. The cache location must be
writable and have enough space; set `TRANSBOX_CACHE_DIR` to override it. The
profile also needs working space during unlock and save. Do not remove storage
files while Transbox is running.
