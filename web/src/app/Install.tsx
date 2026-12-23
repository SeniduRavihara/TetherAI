import { useEffect, useState } from "react";
import { Download } from "lucide-react";

interface InstallEvent extends Event {
  prompt: () => Promise<void>;
  userChoice: Promise<{ outcome: "accepted" | "dismissed" }>;
}
declare global {
  interface Window {
    tetherInstall?: InstallEvent;
  }
}

/** Shown only while the app can be installed and is not already running as one. */
export function InstallButton({ className = "quiet" }: { className?: string }) {
  const [ready, setReady] = useState(false);
  const [byHand, setByHand] = useState(false);
  useEffect(() => {
    const read = () => setReady(!!window.tetherInstall);
    read();
    // Safari on iPhone and iPad has no install prompt, only its Share menu.
    const apple = /iPhone|iPad/.test(navigator.userAgent);
    setByHand(apple && !matchMedia("(display-mode: standalone)").matches);
    addEventListener("tether-install", read);
    return () => removeEventListener("tether-install", read);
  }, []);
  if (byHand)
    return (
      <p className="hint">
        To install: tap Share, then Add to Home Screen.
      </p>
    );
  if (!ready) return null;
  return (
    <button
      className={className}
      onClick={async () => {
        const event = window.tetherInstall;
        if (!event) return;
        // The browser lets each offer be used once.
        window.tetherInstall = undefined;
        setReady(false);
        await event.prompt();
      }}
    >
      <Download size={15} /> Install app
    </button>
  );
}
