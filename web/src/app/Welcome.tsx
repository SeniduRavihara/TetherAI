import { useState } from "react";
import { Check, Copy, LogOut } from "lucide-react";
import { auth, explain, signIn } from "@/lib/firebase";
import { InstallButton } from "./Install";

export function Splash({ children }: { children?: React.ReactNode }) {
  return (
    <main className="gate">
      <img src="/icon.svg" alt="" width="120" height="112" />
      {children || <p role="status">Connecting…</p>}
    </main>
  );
}

export function SignIn() {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  return (
    <Splash>
      <h1>Your computer, in your pocket</h1>
      <p>Sign in to send coding tasks to your own Linux machine.</p>
      <button
        className="primary"
        disabled={busy}
        onClick={async () => {
          setBusy(true);
          setError("");
          try {
            await signIn();
          } catch (e) {
            const code = (e as { code?: string }).code || "";
            if (!/closed-by-user|cancelled-popup/.test(code))
              setError(explain(e));
          } finally {
            setBusy(false);
          }
        }}
      >
        Continue with Google
      </button>
      <InstallButton />
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </Splash>
  );
}

/** Shown until a computer names this account as its owner. */
export function Pairing({ uid, error }: { uid: string; error: string }) {
  const [copied, setCopied] = useState(false);
  const command = `tetherd pair ${uid} && systemctl --user restart tetherd`;
  return (
    <Splash>
      <h1>Connect your computer</h1>
      <p>Run this on the Linux machine where Tether is installed:</p>
      <pre className="command">{command}</pre>
      <button
        className="primary"
        onClick={async () => {
          await navigator.clipboard.writeText(command);
          setCopied(true);
          setTimeout(() => setCopied(false), 2000);
        }}
      >
        {copied ? <Check size={16} /> : <Copy size={16} />}
        {copied ? "Copied" : "Copy command"}
      </button>
      <p className="hint" role="status">
        This page continues by itself once the computer connects.
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <button className="quiet" onClick={() => auth.signOut()}>
        <LogOut size={14} /> Use another account
      </button>
    </Splash>
  );
}
