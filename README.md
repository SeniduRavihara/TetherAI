# Tether

Send coding tasks to your Linux computer from your phone. A daemon on the computer runs the Antigravity CLI (`agy`) in a sandbox, on a separate Git branch, and sends back progress, the diff, screenshots and a preview link. Nothing is pushed until you tap **Push branch**.

## How it works

```
Phone app (web/)  <──>  Firestore  <──>  tetherd  ──>  bubblewrap sandbox: agy, dev server
                                            │
Desktop app (tether-ui)  <── Unix socket ───┘
```

1. You write a task on the phone, in the desktop app, or with `tetherd run`.
2. `tetherd` creates a Git worktree on a new branch, `tether/<job id>`, and runs `agy` in it.
3. The daemon commits the result, starts the project's dev server and takes screenshots.
4. If the project has a remote named `origin`, the job waits for your approval, then pushes its branch. Your base branch is never changed.

Follow-up messages continue the same conversation on top of the last change.

## Install

You need Rust, Git, `bubblewrap`, `xdg-dbus-proxy`, a systemd user session and a signed-in `agy`. `cloudflared` (public previews) and Chrome (screenshots) are optional.

```sh
./packaging/install.sh
```

The script installs `tetherd` and `tether-ui` in `~/.local/bin`, a desktop entry and a user service. Settings are in `~/.config/tether/config.toml`; [packaging/config.example.toml](packaging/config.example.toml) explains them.

The desktop app and command line work without Firebase:

```sh
tetherd status
tetherd run -p my-site "Make the header sticky"
tetherd run -p my-site --continue "Now make it smaller"
tetherd approve <id>      # or: decline, cancel
tetherd sandbox-selftest
```

## Connect a phone

1. In the Firebase console, create a Firestore database and turn on **Authentication > Google**.
2. Put your project's web settings in `web/src/lib/firebase.ts` and its id in `.firebaserc`.
3. Save a service account key on the computer, run `chmod 600` on it, and set its path in the settings file.
4. Deploy the rules, the index and the app:

   ```sh
   cd web && npm ci && npm run build && cd ..
   firebase deploy --only firestore,hosting
   ```

5. Open the site on your phone, sign in, and run the `tetherd pair …` command that it shows.

Only the paired Google account can use the computer.

For notifications, create a Web Push certificate under **Project settings > Cloud Messaging** and build with its public key: `NEXT_PUBLIC_FIREBASE_VAPID_KEY=… npm run build`.

## What the sandbox protects

A job can write only to its own worktree. It sees a temporary, empty home folder, read-only system files, and the folders in `toolchain_binds`. Memory, process count and time are limited. SSH keys, cloud credentials, registry tokens and other projects are not mounted, and hooks added by a job do not run when the daemon uses Git.

Know the limits:

- **The network is shared.** A job can reach the internet and services on this computer and your local network.
- **The agent can reach your keyring.** `agy` needs the Secret Service to sign in, so a job could read other secrets in an unlocked keyring. Install commands and dev servers do not get this access.
- **Previews can be public.** With `tunnel = true`, anyone who has the random address can open the preview until it stops.
- **Prompts, diffs, logs and screenshots of phone jobs are stored in your Firestore.**

## Development

| Path | Purpose |
| --- | --- |
| `crates/tether-core` | Jobs, settings, SQLite storage |
| `crates/tether-engine` | Runs jobs: queue, limits, approval, recovery |
| `crates/tether-sandbox` | bubblewrap and systemd limits |
| `crates/tether-agy` | Runs `agy` and reads its output |
| `crates/tether-git` | Worktrees, diffs, history graph |
| `crates/tether-preview` | Dev servers, tunnels, screenshots |
| `crates/tether-firebase` | Firestore and notifications over REST |
| `crates/tether-ipc` | Protocol of the local socket |
| `crates/tetherd` | Daemon and command line |
| `crates/tether-ui` | Desktop app (Slint) |
| `web` | Phone app (Next.js, static export) |

```sh
cargo test --workspace
cd web && npm run typecheck && npm run test:rules
firebase emulators:exec --only firestore --project demo-tether "cargo test -p tether-firebase"
```

The tests never contact a live Firebase project.
