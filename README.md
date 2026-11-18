# Tether (TetherAI)

> Text your Linux machine from your phone. A lightweight Rust daemon listens to Firebase in real time, runs the Antigravity CLI (`agy`) inside a disposable `bwrap` sandbox, and delivers live logs, diff stats, Chromium screenshots, and preview links back to your mobile device. Any outbound operation (push, deploy) awaits your explicit mobile approval tap.

---

## Architecture Overview

- **`tetherd`**: Headless Rust daemon running as a `systemd` user service. Owns the Firestore gRPC listener, sandbox manager, `agy` runner, dev server preview, and local IPC socket.
- **`tether-ui`**: Desktop companion app built with [Slint](https://slint.dev/) connecting via `$XDG_RUNTIME_DIR/tether.sock`.
- **`tether-web`**: Mobile-first Next.js PWA with Firebase Auth, Firestore real-time listeners, and Web Push notifications (FCM).

---

## Workspace Layout

```
TetherAI/
├── Cargo.toml                  # Cargo workspace definition
├── crates/
│   ├── tether-core/            # Domain models, state machine, job types
│   ├── tether-firebase/        # Firestore gRPC listener, claims, heartbeat
│   ├── tether-agy/             # agy runner & streaming NDJSON parser
│   ├── tether-sandbox/         # bwrap + systemd-run container isolation
│   ├── tether-preview/         # Dev preview server & headless Chrome screenshots
│   ├── tether-git/             # Git worktree lifecycle & diff stats
│   ├── tether-ipc/             # Unix socket IPC protocol
│   ├── tetherd/                # Headless daemon binary
│   └── tether-ui/              # Slint desktop GUI binary
├── web/                        # Next.js mobile PWA client
└── packaging/                  # systemd user unit & sample configuration
```

---

## Security Boundaries

1. **Strict Sandboxing**: Every job runs inside an isolated `bubblewrap` container with an ephemeral tmpfs home, read-only system binds, and cgroup resource limits (`systemd-run`).
2. **Read-Only Access**: Zero write access to host files or `$HOME`. Only the dedicated ephemeral `git worktree` is mounted read-write.
3. **Secret Isolation**: Host SSH keys, cloud tokens, and environment secrets are never mounted into the sandbox.
4. **Approval Gate**: Branch publishing (`git push`) occurs solely from the host daemon after you tap "Approve" on your phone.
