# Security Policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| 0.1.x   | ✅        |

## Reporting a vulnerability

Please **do not** open public Issues for security vulnerabilities. Report them
privately via GitHub Security Advisories ("Report a vulnerability") or email
**security@orbicrew.dev** with:

- a description of the issue and impact,
- reproduction steps or a proof of concept,
- affected version / commit,
- any suggested mitigation.

We aim to acknowledge reports within 72 hours and will credit reporters unless
requested otherwise.

## Security model & hardening notes

- **Secrets at rest:** agent secrets (API keys, tokens) are encrypted with
  AES-256-GCM using a key derived from `ORBICREW_SECRET_KEY` or the generated
  `<DATA_DIR>/.secret_key` (mode 0600). Secrets are never returned by the API —
  only their key names (`secret_keys`) and a `has_secrets` flag.
- **Passwords:** PBKDF2-HMAC-SHA256, 60 000 iterations, per-user salt.
- **Sessions:** HMAC-SHA256 signed bearer tokens with expiry.
- **Auth / RBAC:** set `ORBICREW_AUTH_ENABLED=true` for shared deployments.
  Roles: `viewer` (read-only), `operator` (tasks + agents), `admin` (users +
  settings). **Auth is disabled by default for local single-user use** — bind
  to `127.0.0.1` or enable auth before exposing OrbiCrew to a network.
- **Change the default admin password** (`orbicrew passwd admin <new-password>`)
  before enabling auth on any public host.
- **Agent execution:** OrbiCrew intentionally runs configured CLIs, MCP servers,
  HTTP endpoints and sidecar plugins with the privileges of the server process.
  Only register agents and plugins you trust. Review manifests before placing
  them into `ORBICREW_PLUGINS_DIR`.
- **CORS:** the API allows any origin for ease of local development; put it
  behind a reverse proxy / restrict CORS for public deployments.
- **Workspaces:** each task gets an isolated workspace directory under
  `ORBICREW_WORKSPACE_ROOT/<task_id>/work`. Workspaces are **not** an OS-level
  sandbox — use containers, dedicated users or OS sandboxing for untrusted code.
- **Logs:** never paste secrets into issues; logs show adapter command lines
  and outputs, not decrypted secrets.
