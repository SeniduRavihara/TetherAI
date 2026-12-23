import { useEffect, useRef, useState } from "react";

// Browsers ship this API without TypeScript types.
interface Recognition {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: (event: {
    results: ArrayLike<ArrayLike<{ transcript: string }>>;
  }) => void;
  onend: () => void;
  start(): void;
  stop(): void;
  abort(): void;
}

type Language = "en-US" | "si-LK";

function recognizer(): (new () => Recognition) | undefined {
  if (typeof window === "undefined") return undefined;
  const w = window as unknown as Record<string, new () => Recognition>;
  return w.SpeechRecognition || w.webkitSpeechRecognition;
}

export function useDictation(
  prompt: string,
  setPrompt: (text: string) => void,
) {
  const [supported, setSupported] = useState(false);
  const [listening, setListening] = useState(false);
  const [language, setLanguage] = useState<Language>("en-US");
  const current = useRef<Recognition | null>(null);

  useEffect(() => {
    setSupported(!!recognizer());
    if (localStorage.getItem("tether.speech") === "si-LK") setLanguage("si-LK");
    return () => current.current?.abort();
  }, []);

  const stop = () => current.current?.stop();
  return {
    supported,
    listening,
    language,
    stop,
    switchLanguage() {
      stop();
      const next = language === "en-US" ? "si-LK" : "en-US";
      localStorage.setItem("tether.speech", next);
      setLanguage(next);
    },
    toggle() {
      const Recognizer = recognizer();
      if (listening || !Recognizer) return stop();
      const session = new Recognizer();
      session.continuous = true;
      session.interimResults = true;
      session.lang = language;
      const before = prompt.trim() ? `${prompt.trim()} ` : "";
      session.onresult = ({ results }) => {
        const heard = Array.from(results, (r) => r[0].transcript).join("");
        setPrompt((before + heard.trim()).slice(0, 4000));
      };
      session.onend = () => setListening(false);
      current.current = session;
      session.start();
      setListening(true);
    },
  };
}
