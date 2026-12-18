# Security Policy

## Supported Versions

Security updates are applied to the latest release line (`1.x`) on the `main` branch.

## Built-in Security Protections

Mask Download Manager includes defense-in-depth protections for untrusted URLs, archives, and credentials:

- **SSRF & DNS-Rebinding Prevention**: HTTP requests and redirect hops validate hostnames/schemes (`SafeDnsResolver`) and reject non-public/loopback/link-local/cloud-metadata IP addresses by default. Cross-origin redirects strip `Authorization` and `Cookie` headers.
- **Encrypted Credential Storage**: Stored passwords, cookies, proxy passwords, and authorization headers are encrypted at rest via Windows DPAPI (`dpapi:v1:`) and redacted from diagnostic logs, backups, and support bundles.
- **Archive & Binary Verification**: Managed runtime downloads (`yt-dlp`, `FFmpeg & FFprobe`, `aria2`, `Deno`) are fetched from strict upstream allowlists with SHA-256 verification, ZIP-slip traversal checks, entry-count caps (`10,000`), and PE header validation.
- **Subprocess Isolation**: `aria2c` binds strictly to `127.0.0.1` with a per-session random `--rpc-secret`; `yt-dlp` extra flags and `--cookies-from-browser` inputs are sanitized against allowlists.

## Reporting a Vulnerability

If you discover a security vulnerability, **please do not open a public GitHub issue with exploit details**. Instead:

1. Use **GitHub Private Vulnerability Reporting** under the repository's **Security** tab (`Security -> Advisories -> Report a vulnerability`), or
2. Open a minimal issue asking maintainers for a private contact channel before sharing technical details.

Please include affected version/commit, reproduction steps, and potential impact. We aim to acknowledge reports within 72 hours.
