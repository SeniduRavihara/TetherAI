"use client";

import React, { useEffect, useState, useRef } from "react";
import { auth, db, createJob, JobData } from "@/lib/firebase";
import { onAuthStateChanged, signInAnonymously, User } from "firebase/auth";
import { collection, doc, onSnapshot, query, where } from "firebase/firestore";
import {
  ArrowUp,
  ArrowUpRight,
  Braces,
  ChevronDown,
  Code2,
  FolderGit2,
  History,
  Laptop,
  Layers,
  ListChecks,
  Menu,
  MessageSquare,
  Mic,
  MicOff,
  Plus,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { active, Turn } from "./Turn";

const device = "fedora-workstation";
const starters = [
  {
    icon: Code2,
    title: "Edit interface",
    text: "Change the page title to ",
    tone: "lilac",
  },
  {
    icon: ListChecks,
    title: "Run tests",
    text: "Run the tests and summarize any failures.",
    tone: "sage",
  },
  {
    icon: Braces,
    title: "Review code",
    text: "Review the current changes and suggest improvements.",
    tone: "sand",
  },
];
export default function Home() {
  const [user, setUser] = useState<User | null>(null);
  const [jobs, setJobs] = useState<JobData[]>([]);
  const [selected, select] = useState<string | null>(null);
  const [projects, setProjects] = useState([
    "test-repo",
    "srilankabusiness.lk",
    "construction.lk",
  ]);
  const [project, setProject] = useState("test-repo");
  const [prompt, setPrompt] = useState("");
  const [effort, setEffort] = useState("medium");
  const [submitting, setSubmitting] = useState(false);
  const [menu, setMenu] = useState(false);
  const [error, setError] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const restored = useRef(false);
  // Voice Typing State
  const [isListening, setIsListening] = useState(false);
  const [speechLanguage, setSpeechLanguage] = useState<"en-US" | "si-LK">(
    "en-US",
  );
  const recognitionRef = React.useRef<any>(null);

  const toggleVoiceTyping = () => {
    const SpeechRecognition =
      (window as any).SpeechRecognition ||
      (window as any).webkitSpeechRecognition;

    if (!SpeechRecognition) {
      alert(
        "Voice speech recognition is not supported in this browser. Please use Google Chrome on your phone or desktop.",
      );
      return;
    }

    if (isListening) {
      if (recognitionRef.current) {
        recognitionRef.current.stop();
      }
      setIsListening(false);
      return;
    }

    try {
      const recognition = new SpeechRecognition();
      recognition.continuous = true;
      recognition.interimResults = true;
      recognition.lang = speechLanguage;

      const baseText = prompt;

      recognition.onstart = () => {
        setIsListening(true);
      };

      recognition.onresult = (event: any) => {
        let transcript = "";
        for (let i = 0; i < event.results.length; i++) {
          transcript += event.results[i][0].transcript;
        }

        const prefix = baseText.trim() ? `${baseText.trim()} ` : "";
        setPrompt(`${prefix}${transcript.trim()}`);
      };

      recognition.onerror = (event: any) => {
        console.warn("Speech recognition error:", event.error);
        if (event.error !== "no-speech") {
          setIsListening(false);
        }
      };

      recognition.onend = () => {
        setIsListening(false);
      };

      recognitionRef.current = recognition;
      recognition.start();
    } catch (err) {
      console.error("Failed to start speech recognition:", err);
      setIsListening(false);
    }
  };

  useEffect(
    () =>
      onAuthStateChanged(auth, (u) => {
        setUser(u);
        if (!u)
          signInAnonymously(auth).catch((e) =>
            setError("Could not connect to Firebase. " + e.message),
          );
      }),
    [],
  );
  useEffect(() => {
    if (!user) return;
    const stop = onSnapshot(
      query(collection(db, "jobs"), where("ownerUid", "==", user.uid)),
      (snap) => {
        const rows = snap.docs
          .map((d) => ({ ...d.data(), id: d.id }) as JobData)
          .sort(
            (a, b) =>
              (b.createdAt?.toMillis() ?? Infinity) -
              (a.createdAt?.toMillis() ?? Infinity),
          );
        setJobs(rows);
        if (!restored.current) {
          restored.current = true;
          const previous = localStorage.getItem("tether.chat." + user.uid);
          if (rows.some((j) => (j.options?.threadId || j.id) === previous))
            select(previous);
        }
      },
      (e) => setError(e.message),
    );
    const stopDevice = onSnapshot(
      doc(db, "devices", device),
      (snap) => {
        const names = snap.data()?.projects;
        if (
          Array.isArray(names) &&
          names.length &&
          names.every((n) => typeof n === "string")
        ) {
          setProjects(names);
          setProject((current) =>
            names.includes(current) ? current : names[0],
          );
        }
      },
      (e) => setError(e.message),
    );
    return () => {
      stop();
      stopDevice();
    };
  }, [user]);

  const threads = new Map<string, JobData[]>();
  for (const j of jobs) {
    const id = j.options?.threadId || j.id;
    if (!threads.has(id)) threads.set(id, []);
    threads.get(id)!.push(j);
  }
  const turns = [...(threads.get(selected || "") || [])].sort(
    (a, b) => (a.options?.turn || 0) - (b.options?.turn || 0),
  );
  const root = turns[0];
  const last = turns[turns.length - 1];
  const parent = [...turns].reverse().find((j) => j.resumable) || last;
  const busy = !!last && active(last);
  const repo = root?.projectId || project;
  useEffect(() => {
    scroll.current?.scrollTo({ top: scroll.current.scrollHeight });
  }, [selected, turns.length, last?.status]);
  useEffect(() => () => recognitionRef.current?.abort(), []);
  function openChat(id: string | null) {
    recognitionRef.current?.abort();
    restored.current = true;
    select(id);
    setMenu(false);
    setError("");
    setPrompt("");
    if (user) localStorage.setItem("tether.chat." + user.uid, id || "");
  }
  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (
      !prompt.trim() ||
      !user ||
      submitting ||
      busy ||
      (selected && !root)
    )
      return;
    recognitionRef.current?.stop();
    setSubmitting(true);
    setError("");
    try {
      const id = await createJob(
        user.uid,
        root?.deviceId || device,
        repo,
        prompt.trim(),
        {
          effort,
          turn: (last?.options?.turn || 0) + 1,
          ...(selected
            ? { threadId: selected, parentJobId: (parent || last)?.id }
            : {}),
        },
      );
      openChat(selected || id);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <main className="studio">
      {menu && (
        <button
          className="scrim"
          aria-label="Close history"
          onClick={() => setMenu(false)}
        />
      )}
      <aside className={menu ? "sidebar opened" : "sidebar"}>
        <div className="brand">
          <img className="brand-mark" src="/icon.svg" alt="" width="40" height="38" />
          Tether<span>AI</span>
          <button
            className="mobile-close"
            aria-label="Close history"
            onClick={() => setMenu(false)}
          >
            <X size={18} />
          </button>
        </div>
        <button
          className="new-chat"
          disabled={submitting}
          onClick={() => openChat(null)}
        >
          <Plus size={17} />
          New conversation
        </button>
        <div className="rail-label">
          <History size={14} />
          History
        </div>
        <div className="history">
          {!threads.size && <p>Your conversations will appear here.</p>}
          {[...threads].map(([id, items]) => {
            const first =
              items.find((j) => j.id === id) || items[items.length - 1];
            return (
              <button
                disabled={submitting}
                className={id === selected ? "current" : ""}
                key={id}
                onClick={() => openChat(id)}
              >
                <MessageSquare size={15} />
                <span>
                  <strong>{first.prompt}</strong>
                  <small>{first.projectId}</small>
                </span>
              </button>
            );
          })}
        </div>
        <div className="machine">
          <Laptop size={20} />
          <span>
            <small>Execution host</small>
            {root?.deviceId || device}
          </span>
        </div>
      </aside>
      <section className="chat">
        <header>
          <button
            className="mobile-toggle"
            aria-label="Open conversation history"
            onClick={() => setMenu(true)}
          >
            <Menu size={20} />
          </button>
          <Layers size={17} />
          <span>Workspace</span>
          <i>/</i>
          <strong>{root ? root.prompt : "New conversation"}</strong>
        </header>
        <div className="timeline" ref={scroll}>
          <div className="reading">
            {root ? (
              turns.map((j) => <Turn key={j.id} job={j} />)
            ) : (
              <div className="welcome">
                <div className="illustration" aria-hidden="true">
                  <img src="/icon.svg" alt="" width="160" height="150" />
                </div>
                <h1>What are we building?</h1>
                <p>
                  Choose a project and describe your first change.
                  <br />
                  Follow up here as the code takes shape.
                </p>
                <div className="starters">
                  {starters.map(({ icon: Icon, title, text, tone }) => (
                    <button
                      key={title}
                      onClick={() => {
                        setPrompt(text);
                        input.current?.focus();
                      }}
                    >
                      <span className={tone}>
                        <Icon size={18} />
                      </span>
                      {title}
                      <ArrowUpRight size={14} />
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>
        <div className="compose-wrap">
          <div className="reading">
            {error && (
              <p className="error" role="alert">
                {error}
              </p>
            )}
            {last && !busy && parent && parent.id !== last.id && (
              <p className="resume-note">
                Your next edit will use the last saved code revision.
              </p>
            )}
            <form onSubmit={submit} className="composer">
                <div className="repo">
                  <FolderGit2 size={15} />
                  {root ? (
                    repo
                  ) : (
                    <select
                      aria-label="Project"
                      value={project}
                      onChange={(e) => setProject(e.target.value)}
                    >
                      {projects.map((p) => (
                        <option key={p}>{p}</option>
                      ))}
                    </select>
                  )}
                  {!root && <ChevronDown size={13} />}
                </div>
                <textarea
                  ref={input}
                  aria-label="Message to Tether"
                  placeholder={
                    busy
                      ? "Draft your next edit while Tether works…"
                      : root
                        ? "Ask for another change…"
                        : "Describe a change to your code…"
                  }
                  value={prompt}
                  maxLength={4000}
                  onChange={(e) => setPrompt(e.target.value)}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Enter" &&
                      !e.shiftKey &&
                      !e.nativeEvent.isComposing &&
                      !window.matchMedia("(pointer: coarse)").matches
                    ) {
                      e.preventDefault();
                      e.currentTarget.form?.requestSubmit();
                    }
                  }}
                />
                <div className="toolbar">
                  <label>
                    <SlidersHorizontal size={14} />
                    <select
                      aria-label="Thinking effort"
                      value={effort}
                      onChange={(e) => setEffort(e.target.value)}
                    >
                      {["low", "medium", "high"].map((v) => (
                        <option key={v} value={v}>
                          {v[0].toUpperCase() + v.slice(1)} effort
                        </option>
                      ))}
                    </select>
                  </label>
                  <div>
                    <button
                      type="button"
                      aria-label="Switch voice language"
                      onClick={() =>
                        setSpeechLanguage(
                          speechLanguage === "en-US" ? "si-LK" : "en-US",
                        )
                      }
                    >
                      {speechLanguage === "en-US" ? "EN" : "SI"}
                    </button>
                    <button
                      type="button"
                      aria-label={
                        isListening ? "Stop recording" : "Dictate message"
                      }
                      aria-pressed={isListening}
                      onClick={toggleVoiceTyping}
                    >
                      {isListening ? <MicOff size={17} /> : <Mic size={17} />}
                    </button>
                    <button
                      type="submit"
                      className="send"
                      aria-label="Send message"
                      disabled={!user || !prompt.trim() || submitting || busy}
                    >
                      <ArrowUp size={18} />
                    </button>
                  </div>
                </div>
              </form>
          </div>
        </div>
      </section>
    </main>
  );
}
