# Security Policy

## Supported Versions

Security fixes are released for the latest minor version of Lane.

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, use [GitHub Private Vulnerability Reporting](https://github.com/try-lane/lane/security/advisories/new) on this repository. Include:

- A clear description of the issue and affected component (`lane-core`, Tauri shell, theme engine, plugin sandbox, or authentication/vault).
- Reproduction steps or a minimal proof of concept.
- Potential impact (e.g., sandbox escape, token exposure, SSRF, arbitrary file write).

We aim to acknowledge reports within 48 hours and coordinate a fix before public disclosure.

## Security Model Summary

- **Themes (`.lanetheme`)** contain zero JavaScript. Both the Rust validator and the WebView CSP reject scripts, inline event handlers, and external CSS/URL imports.
- **Plugins** run inside sandboxed iframes without Tauri IPC access and communicate strictly through `Core::dispatch` with explicit per-permission user approval.
- **Secrets** (Microsoft OAuth and third-party provider tokens) stay inside `lane-core`, stored in an authenticated encrypted vault backed by the OS keychain.
