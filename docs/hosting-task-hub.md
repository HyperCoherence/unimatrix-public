# Hosting the Task Hub

The Task Hub is a lightweight, account-free relay that forwards end-to-end sealed messages between paired devices and cannot read them. You can use the hosted default (`https://unimatrix-eu.identivero.com`), run your own instance, or disable it completely on a local network (see [Security & Pairing](security.md#without-the-task-hub)).

## Ways to run it

The Windows installer and the Linux packages are on [hypercoherence.com/unimatrix](https://hypercoherence.com/unimatrix). On a server, [step 2 of the server guide](install-bridge-server.md#2-get-the-files) downloads and checks a package from a shell, with the key `linux-x64-hub-deb` or `linux-x64-hub-tar`. Docker builds the Task Hub from the source code, in a checkout of this repository. There is no package for a Mac.

| Deployment | Configuration | Data and logs |
| --- | --- | --- |
| **Windows** (from the installer, with **Task Hub server** selected) | `%ProgramData%\UniMatrix\Hub\hub.env`, then `net stop UniMatrixHub && net start UniMatrixHub` | Beside config: `hub.db` and `hub.log` |
| **Linux** (`unimatrix-hub_*.deb`) | `/etc/unimatrix-hub/hub.env`, then `sudo systemctl restart unimatrix-hub` | `/var/lib/unimatrix-hub` and `journalctl -u unimatrix-hub` |
| **Docker** (`docker compose up -d --build`) | `environment:` in `docker-compose.yml` | `task-hub-data` volume and `docker logs unimatrix-task-hub` |

The hosted Task Hub runs in Docker behind Caddy. A standalone Linux tarball (`unimatrix-hub-*-linux-x86_64.tar.gz`) includes the binary, systemd unit, and config template for non-Debian distributions. Running manually via `unimatrix-hub --config <file>` reads a settings file, with environment variables taking precedence.

On Windows, the installer opens the firewall for the TCP ports `hub.env` names, and for none while the Task Hub listens only on this computer. After changing an address, a port or the domain, run the installer again. Only administrators can change `hub.env`: the service reads it and writes its data beside it. If another account made `%ProgramData%\UniMatrix` or the folder in it before the Task Hub was installed, the installer moves that folder aside under a new name and says so in its log (`Setup Log ….txt` in `%TEMP%`).

## Built-in HTTPS (Let's Encrypt)

Set `HUB_DOMAIN` and the Task Hub automatically obtains and renews a Let's Encrypt certificate and serves HTTPS on port 443 (must be reachable from the internet; no reverse proxy required). The Windows installer prompts for the domain when Task Hub is selected. Without `HUB_DOMAIN`, it listens locally for a reverse proxy in front of it.

## Configuration reference

| Variable | Description |
| --- | --- |
| `HUB_DOMAIN` | Domain name (or comma-separated list). Enables built-in HTTPS via ACME. |
| `HUB_ACME_EMAIL` | Contact email sent to Let's Encrypt for certificate expiration notices. |
| `HUB_HTTPS_ADDR` | HTTPS bind address (default `0.0.0.0:443`). |
| `HUB_ADDR` | Plain HTTP bind address (default `0.0.0.0:8787`; disabled once `HUB_DOMAIN` is set). |
| `HUB_DB` | SQLite database path (default `hub.db` beside config file). |
| `HUB_ACME_CACHE` | Certificate cache directory (default `acme` beside database). |
| `HUB_ACME_STAGING` | Set to `1` to use Let's Encrypt staging certificates for testing without rate limits. |
| `HUB_ACME_DIRECTORY`, `HUB_ACME_ROOT` | Custom ACME directory URL (e.g., private CA) and trusted PEM root certificates. |
| `HUB_RELAY_MB` | Memory cap in MB for in-flight messages (default `256`; messages expire after at most 10 minutes). |
| `HUB_TRUSTED_PROXIES` | Comma-separated proxy IPs or CIDRs whose `X-Forwarded-For` header is trusted (default empty). Required behind Caddy, nginx, or another reverse proxy so rate limits count each client rather than the proxy; a startup warning is logged once if forwarding headers arrive from an untrusted peer. |
| `HUB_FCM_CREDENTIALS` | Path to Firebase service account JSON for Android wake alerts (see [Building for Android and iPhone](building-phones.md)). Rate-limited to 30 alerts per App, 300 per address (1,200 per IPv6 `/48`), and 3,000 hub-wide per 10 minutes, with at most 32 concurrent outbound sends; without it, alerts are dropped and everything else works. |

Live updates have a separate 8 MiB of memory alongside `HUB_RELAY_MB`. A Task Hub that supports them lists `ephemeral` in the `capabilities` returned by `GET /v1/version`. An older Task Hub still works, with slower activity updates.

## Production checklist

- **Require HTTPS:** the App and Bridge Service refuse plain `http://` for any non-localhost Task Hub.
- **Reverse proxy (`HUB_TRUSTED_PROXIES`):** set `HUB_TRUSTED_PROXIES` to the reverse proxy's IP or Docker bridge subnet (never a public range). Client addresses stay in memory only (IPv6 counted by `/64` and `/48`) and are never logged or written to disk.
- **Long-poll timeouts:** every connected machine and open App holds a long-poll request open for up to 25 seconds. Ensure your reverse proxy timeout exceeds 25 seconds.
- **File descriptor limits:** allow at least 1 open file per connected device on the Task Hub (`docker-compose.yml` and the systemd unit configure `262144`) and 2 per device on a reverse proxy.
- **Run a single instance:** in-flight messages live in memory, so multiple Task Hub instances behind one hostname will not see each other's messages.
- **Restarts:** restarting the Task Hub drops only in-flight messages; machines and Apps automatically reconnect within seconds and retry.

## Performance and load testing

The Task Hub writes to SQLite only when device registrations or trust lists change, so idle connections cost memory and almost no CPU. Benchmarked on a 16-core desktop (local loopback):

| Workload | Result |
| --- | --- |
| 10,000 concurrent connections | 345 MB RAM |
| Single CPU core | ~1,900 round-trip requests/sec |
| 5,000 users polling every 5 seconds | Median 3 ms, p99 10 ms, under half a core |

Run the load test on your own server:

```bash
cargo test -p unimatrix-hub --release --test load -- --ignored --nocapture
```

Set `LOAD_USERS` to customize concurrency (default `1000`).
