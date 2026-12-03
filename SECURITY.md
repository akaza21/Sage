# Security Policy

## Supported Versions

Security fixes are applied to the `main` branch and included in the latest `0.1.x` build.

| Version | Supported |
| --- | --- |
| `main` / `0.1.x` | Yes |
| Older snapshots | No |

## Reporting a Vulnerability

**Do not open a public GitHub issue for security vulnerabilities.**

Please report suspected vulnerabilities privately using GitHub Security Advisories:

- <https://github.com/akaza21/Sage/security/advisories/new>

Include as much of the following as you can:

- A clear description of the vulnerability and affected component (for example, Tauri IPC, CSP/WebView boundary, ACP transport, browser preview, or Git/process execution).
- Minimal reproduction steps or a proof of concept.
- Your OS, Sage version/commit SHA, and any relevant configuration.

### What to Expect

- **Acknowledgement:** We aim to acknowledge new reports within 3 business days.
- **Triage & Fix:** Confirmed vulnerabilities are prioritized for a fix and regression test before public disclosure.
- **Coordinated Disclosure:** We will coordinate disclosure timing with you and credit reporters who wish to be named in the advisory or changelog.

## Security Architecture Summary

Sage enforces defense in depth across its native host and UI:

- **Strict Tauri CSP:** Production builds enforce `script-src 'self'` with an explicit allowlisted `connect-src`, `object-src 'none'`, `base-uri 'none'`, and `form-action 'none'`.
- **No Generic Shell or Filesystem IPC:** All Tauri commands are typed, scoped to the main WebView capability, and validate canonical workspace containment.
- **Out-of-Process Harness Containment:** Agent harnesses execute out of process with Windows Job Objects or Unix process groups and bounded framing/timeouts.
- **Debug Bridge Isolation:** The `browser-bridge` dev feature listens on loopback (`127.0.0.1`) only, checks `Host`/`Origin` with single-use pairing codes, and cannot be compiled into release builds. Never share single-use pairing URLs in logs or issues.
