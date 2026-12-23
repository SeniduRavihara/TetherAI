"use client";

import { useEffect, useState } from "react";
import { collection, onSnapshot, orderBy, query } from "firebase/firestore";
import {
  ArrowUpRight,
  ChevronDown,
  CircleAlert,
  FileDiff,
  GitBranch,
  RotateCcw,
  Square,
  Terminal,
  Wrench,
} from "lucide-react";
import {
  cancelJob,
  db,
  decideJob,
  explain,
  isActive,
  Job,
  Log,
  Screenshot,
  Status,
} from "@/lib/firebase";
import { Markdown } from "./Markdown";

const LABELS: Record<Status, [string, string]> = {
  queued: ["Queued", "live"],
  preparing: ["Preparing", "live"],
  running: ["Working", "live"],
  verifying: ["Building preview", "live"],
  publishing: ["Pushing", "live"],
  awaiting_approval: ["Needs your approval", "waiting"],
  succeeded: ["Done", "ok"],
  succeeded_no_push: ["Saved on your computer", "ok"],
  failed: ["Failed", "bad"],
  canceled: ["Canceled", "off"],
  rejected: ["Not started", "bad"],
  timed_out: ["Timed out", "bad"],
};

function elapsed(job: Job, now: number) {
  const start = job.startedAt?.toMillis();
  if (!start) return "";
  const end = job.finishedAt?.toMillis() ?? now;
  const seconds = Math.max(0, Math.round((end - start) / 1000));
  return seconds < 60
    ? `${seconds}s`
    : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

/** Removes the notes the agent leaves for Tether, such as [ACTION:PREVIEW]. */
const withoutMarkers = (text: string) => text.replace(/\[ACTION:\w+\]/g, "");

/** An answer is stored in pieces that can end inside a word, so put them back together. */
function joinText(logs: Log[]) {
  const joined: Log[] = [];
  for (const log of logs) {
    const last = joined.at(-1);
    if (log.kind === "text" && last?.kind === "text") last.text += log.text;
    else joined.push({ ...log });
  }
  return joined.map((l) => ({ ...l, text: withoutMarkers(l.text) }));
}

/** Subscribes to one part of a job while `on` is true. */
function usePart<T>(id: string, part: string, order: string, on: boolean) {
  const [items, setItems] = useState<T[]>([]);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!on) return;
    return onSnapshot(
      query(collection(db, "jobs", id, part), orderBy(order)),
      (snap) => {
        setError("");
        setItems(snap.docs.map((d) => d.data() as T));
      },
      (e) => setError(explain(e)),
    );
  }, [id, part, order, on]);
  return { items, error };
}

export function Turn({
  job,
  now,
  online,
  retry,
}: {
  job: Job;
  now: number;
  online: boolean;
  retry?: () => void;
}) {
  const live = isActive(job);
  const [showLog, setShowLog] = useState(false);
  const [pending, setPending] = useState(false);
  const [actionError, setActionError] = useState("");
  // This page shows a new job before the server has stored it, and reading its parts is
  // refused until then. They only exist once the computer has taken the job.
  const taken = job.status !== "queued";
  const logs = usePart<Log>(job.id, "logs", "seq", taken && (live || showLog));
  const shots = usePart<Screenshot>(
    job.id,
    "screenshots",
    "label",
    !!job.screenshotCount,
  );
  const [label, tone] = LABELS[job.status] ?? [job.status, "off"];
  const streamed = withoutMarkers(
    logs.items
      .filter((l) => l.kind === "text")
      .map((l) => l.text)
      .join(""),
  );
  const step = logs.items.filter((l) => l.kind !== "text").at(-1);
  const answer = job.summary || (live ? streamed : "");
  const diff = job.diffStat?.filesChanged ? job.diffStat : undefined;
  const error = actionError || logs.error || shots.error;

  async function act(action: () => Promise<void>) {
    setPending(true);
    setActionError("");
    try {
      await action();
    } catch (e) {
      setActionError(explain(e));
    } finally {
      setPending(false);
    }
  }

  return (
    <article className="turn">
      <div className="question">
        <p>{job.prompt}</p>
      </div>
      <div className="answer-label">
        <b>Tether</b>
        <span className={`status ${tone}`} role="status">
          {job.status === "queued" && !online
            ? "Waiting for your computer"
            : label}
        </span>
        <small>{elapsed(job, now)}</small>
        {live && job.status !== "publishing" && (
          <button
            className="stop"
            disabled={pending || job.cancelRequested}
            onClick={() => act(() => cancelJob(job.id))}
          >
            <Square size={11} fill="currentColor" />
            {job.cancelRequested ? "Stopping…" : "Stop"}
          </button>
        )}
      </div>

      {answer && <Markdown source={answer} />}
      {live && (
        <p className="step" aria-live="polite">
          <span className="spinner" />
          {step?.text ||
            (job.status === "queued" && !online
              ? "Starts when your computer is back online."
              : "Getting started…")}
        </p>
      )}
      {job.error && job.status !== "canceled" && (
        <div className="notice bad" role="alert">
          <CircleAlert size={17} />
          <p>{job.error.message}</p>
        </div>
      )}

      {shots.items.length > 0 && (
        <div className="shots">
          {shots.items.map((shot) => (
            <a
              key={shot.label}
              href={job.previewUrl || job.localPreviewUrl}
              target="_blank"
              rel="noreferrer"
            >
              <img
                src={shot.dataUri}
                alt={`The page ${shot.label} after this change`}
              />
              <small>{shot.label}</small>
            </a>
          ))}
        </div>
      )}
      {(job.previewUrl || job.localPreviewUrl) && (
        <div className="links">
          {job.previewUrl && (
            <a href={job.previewUrl} target="_blank" rel="noreferrer">
              Open preview <ArrowUpRight size={14} />
            </a>
          )}
          {job.localPreviewUrl && (
            <a href={job.localPreviewUrl} target="_blank" rel="noreferrer">
              On this Wi-Fi <ArrowUpRight size={14} />
            </a>
          )}
        </div>
      )}
      {diff && (
        <details className="fold">
          <summary>
            <FileDiff size={15} />
            {diff.filesChanged} {diff.filesChanged === 1 ? "file" : "files"}{" "}
            changed
            <ins>+{diff.insertions}</ins>
            <del>−{diff.deletions}</del>
            <ChevronDown size={14} />
          </summary>
          <pre>{diff.patchPreview}</pre>
          {job.branch && (
            <p className="branch">
              <GitBranch size={13} /> {job.branch}
            </p>
          )}
        </details>
      )}

      {job.status === "awaiting_approval" && (
        <div className="approval">
          {job.approval ? (
            <p role="status">
              {job.approval.granted ? "Pushing…" : "Keeping it local…"}
            </p>
          ) : (
            <>
              <p>
                <b>Push this change?</b> It goes to a new branch on{" "}
                <code>origin</code>. Your main branch stays as it is.
              </p>
              <div>
                <button
                  className="primary"
                  disabled={pending}
                  onClick={() => act(() => decideJob(job.id, true))}
                >
                  Push branch
                </button>
                <button
                  disabled={pending}
                  onClick={() => act(() => decideJob(job.id, false))}
                >
                  Keep local
                </button>
              </div>
            </>
          )}
        </div>
      )}

      <div className="turn-actions">
        <button aria-expanded={showLog} onClick={() => setShowLog(!showLog)}>
          <Terminal size={13} /> Activity
        </button>
        {retry && (
          <button onClick={retry}>
            <RotateCcw size={13} /> Try again
          </button>
        )}
      </div>
      {showLog && (
        <ol className="log">
          {logs.items.length === 0 && <li>Nothing recorded yet.</li>}
          {joinText(logs.items).map((l) => (
            <li key={l.seq} className={l.kind}>
              {l.kind === "tool" && <Wrench size={12} />}
              <span>{l.text}</span>
            </li>
          ))}
        </ol>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </article>
  );
}
