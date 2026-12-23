"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUpRight,
  Bug,
  Code2,
  ListChecks,
  Menu,
  WifiOff,
} from "lucide-react";
import {
  createJob,
  Device,
  explain,
  isActive,
  isOnline,
  Job,
  threadOf,
} from "@/lib/firebase";
import { canAskForPush, registerPush } from "@/lib/push";
import { Composer } from "./Composer";
import { InstallButton } from "./Install";
import { Sidebar, Thread } from "./Sidebar";
import { Turn } from "./Turn";
import { useNow, useTether, useUser } from "./useTether";
import { Pairing, SignIn, Splash } from "./Welcome";

const STARTERS = [
  { icon: Code2, title: "Change the interface", text: "Change the ", tone: "lilac" },
  {
    icon: ListChecks,
    title: "Run the tests",
    text: "Run the tests and fix any failures.",
    tone: "sage",
  },
  { icon: Bug, title: "Fix a bug", text: "There is a bug: ", tone: "sand" },
];

export default function Home() {
  const user = useUser();
  useEffect(() => {
    if (process.env.NODE_ENV === "production")
      navigator.serviceWorker?.register("/sw.js").catch(() => {});
  }, []);
  if (user === undefined) return <Splash />;
  return user ? <Account key={user.uid} uid={user.uid} /> : <SignIn />;
}

function Account({ uid }: { uid: string }) {
  const { jobs, devices, error, offline } = useTether(uid);
  if (devices?.length)
    return (
      <Workspace uid={uid} jobs={jobs} devices={devices} syncError={error} />
    );
  if (devices || error) return <Pairing uid={uid} error={error} />;
  return (
    <Splash>
      {offline && (
        <p role="status">
          You are offline. Tether continues when you are connected again.
        </p>
      )}
    </Splash>
  );
}

function toThreads(jobs: Job[]): { list: Thread[]; turns: Map<string, Job[]> } {
  const turns = new Map<string, Job[]>();
  for (const job of jobs) {
    const id = threadOf(job);
    turns.set(id, [job, ...(turns.get(id) ?? [])]);
  }
  const list = [...turns].map(([id, items]) => {
    items.sort((a, b) => (a.options?.turn ?? 0) - (b.options?.turn ?? 0));
    return {
      id,
      title: items[0].prompt,
      project: items[0].projectId,
      last: items[items.length - 1],
    };
  });
  return { list, turns };
}

function Workspace({
  uid,
  jobs,
  devices,
  syncError,
}: {
  uid: string;
  jobs?: Job[];
  devices: Device[];
  syncError: string;
}) {
  const now = useNow(1000);
  const [selected, setSelected] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [chosenProject, setChosenProject] = useState("");
  const [effort, setEffort] = useState("medium");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const [askPush, setAskPush] = useState(false);
  const timeline = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);

  const { list, turns: byThread } = useMemo(() => toThreads(jobs ?? []), [jobs]);
  const turns = (selected && byThread.get(selected)) || [];
  const root = turns[0];
  const last = turns[turns.length - 1];
  const parent = [...turns].reverse().find((j) => j.resumable);
  const busy = !!last && isActive(last);

  const device =
    devices.find((d) => d.id === root?.deviceId) ??
    [...devices].sort(
      (a, b) => (b.lastSeen?.toMillis() ?? 0) - (a.lastSeen?.toMillis() ?? 0),
    )[0];
  const online = isOnline(device, now);
  const project =
    root?.projectId ??
    (device.projects.includes(chosenProject)
      ? chosenProject
      : device.projects[0]);

  // The address holds the open conversation, so Back, reload and notifications work.
  useEffect(() => {
    const read = () => {
      setSelected(decodeURIComponent(location.hash.slice(1)) || null);
      setMenu(false);
      setError("");
      pinned.current = true;
    };
    read();
    setChosenProject(localStorage.getItem("tether.project") ?? "");
    addEventListener("hashchange", read);
    return () => removeEventListener("hashchange", read);
  }, []);
  const open = (id: string | null) => {
    if (id !== selected) location.hash = id ? encodeURIComponent(id) : "";
    setMenu(false);
  };

  useEffect(() => {
    if ("Notification" in window && Notification.permission === "granted")
      registerPush(uid).catch(() => {});
    else canAskForPush().then(setAskPush);
  }, [uid]);

  // Follow new output unless the reader has scrolled up.
  useEffect(() => {
    const box = timeline.current;
    if (!box?.firstElementChild) return;
    const follow = () => {
      if (pinned.current) box.scrollTop = box.scrollHeight;
    };
    follow();
    const observer = new ResizeObserver(follow);
    observer.observe(box.firstElementChild);
    return () => observer.disconnect();
  }, [selected]);

  async function send(text: string) {
    setSending(true);
    setError("");
    pinned.current = true;
    try {
      const id = await createJob(
        { ownerUid: uid, deviceId: device.id, projectId: project, prompt: text },
        {
          effort,
          turn: (last?.options?.turn ?? 0) + 1,
          ...(selected && root ? { threadId: selected } : {}),
          ...(parent ? { parentJobId: parent.id } : {}),
        },
      );
      setPrompt("");
      open(id);
    } catch (e) {
      setError(explain(e));
    } finally {
      setSending(false);
    }
  }

  const missing = !!selected && !!jobs && !root;
  const problem = error || syncError;
  return (
    <main className="studio">
      <Sidebar
        open={menu}
        close={() => setMenu(false)}
        threads={list}
        selected={selected}
        select={open}
        device={device}
        online={online}
        now={now}
        askPush={
          askPush
            ? () => {
                setAskPush(false);
                registerPush(uid).catch((e) => setError(explain(e)));
              }
            : undefined
        }
      />
      <section className="chat">
        <header>
          <button
            className="mobile-toggle"
            aria-label="Open conversation history"
            onClick={() => setMenu(true)}
          >
            <Menu size={20} />
          </button>
          <strong>{root?.prompt ?? "New conversation"}</strong>
          <span className="presence">
            <i className={`dot ${online ? "ok" : "off"}`} />
            {online ? "Online" : "Offline"}
          </span>
        </header>
        <div
          className="timeline"
          ref={timeline}
          onScroll={(e) => {
            const box = e.currentTarget;
            pinned.current =
              box.scrollHeight - box.scrollTop - box.clientHeight < 80;
          }}
        >
          <div className="reading">
            {turns.map((job) => (
              <Turn
                key={job.id}
                job={job}
                now={now}
                online={online}
                retry={
                  job === last &&
                  ["failed", "timed_out", "canceled", "rejected"].includes(
                    job.status,
                  )
                    ? () => send(job.prompt)
                    : undefined
                }
              />
            ))}
            {selected && !jobs && <p role="status">Loading conversation…</p>}
            {missing && <p>This conversation is no longer available.</p>}
            {!selected && (
              <div className="welcome">
                <img src="/icon.svg" alt="" width="132" height="124" />
                <h1>What are we building?</h1>
                <p>Describe a change. Your computer makes it and shows you.</p>
                <div className="starters">
                  {STARTERS.map(({ icon: Icon, title, text, tone }) => (
                    <button
                      key={title}
                      onClick={() => {
                        setPrompt(text);
                        document.querySelector("textarea")?.focus();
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
                <InstallButton className="quiet install" />
              </div>
            )}
          </div>
        </div>
        {!missing && (
          <div className="compose-wrap">
            <div className="reading">
              {problem && (
                <p className="error" role="alert">
                  {problem}
                </p>
              )}
              {!online && (
                <p className="offline">
                  <WifiOff size={14} />
                  {device.id} is offline. Tasks you send will start when it
                  reconnects.
                </p>
              )}
              {project ? (
                <Composer
                  prompt={prompt}
                  setPrompt={setPrompt}
                  projects={device.projects}
                  project={project}
                  setProject={
                    root
                      ? undefined
                      : (name) => {
                          setChosenProject(name);
                          localStorage.setItem("tether.project", name);
                        }
                  }
                  effort={effort}
                  setEffort={setEffort}
                  placeholder={
                    busy
                      ? "Write your next message while Tether works…"
                      : root
                        ? "Ask for another change…"
                        : "Describe a change to your code…"
                  }
                  disabled={sending || busy || (!!selected && !root)}
                  submit={() => send(prompt.trim())}
                />
              ) : (
                <p className="offline">
                  Add a project to ~/.config/tether/config.toml on {device.id},
                  then restart Tether.
                </p>
              )}
            </div>
          </div>
        )}
      </section>
    </main>
  );
}
