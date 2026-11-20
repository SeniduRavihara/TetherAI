"use client";

import { useEffect, useState } from "react";
import { collection, onSnapshot, orderBy, query } from "firebase/firestore";
import {
  ArrowUpRight,
  ChevronDown,
  GitBranch,
  SquareTerminal,
  UserRound,
} from "lucide-react";
import {
  db,
  decideJobApproval,
  JobData,
  LogData,
  requestJobCancel,
} from "@/lib/firebase";

import { Markdown } from "./Markdown";

export const active = (job: JobData) =>
  ["queued", "preparing", "running", "verifying", "publishing"].includes(
    job.status,
  );
const labels: Record<string, string> = {
  succeeded: "Completed",
  succeeded_no_push: "Saved locally",
  awaiting_approval: "Ready for review",
  timed_out: "Timed out",
  SUCCESS: "Completed",
};

export function Turn({ job }: { job: JobData }) {
  const [expanded, setExpanded] = useState(false);
  const [logs, setLogs] = useState<LogData[]>([]);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const live = active(job);
  useEffect(() => {
    if (!live && !expanded) return;
    return onSnapshot(
      query(collection(db, "jobs", job.id, "logs"), orderBy("seq")),
      (snapshot) => setLogs(snapshot.docs.map((d) => d.data() as LogData)),
      (e) => setError(e.message),
    );
  }, [job.id, live, expanded]);

  async function act(action: () => Promise<void>) {
    setPending(true);
    try {
      await action();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setPending(false);
    }
  }
  const streamed = logs
    .filter((l) => l.kind === "text")
    .map((l) => l.text)
    .join("");
  return (
    <article className="turn">
      <div className="question">
        <span className="person">
          <UserRound size={15} />
        </span>
        <p>{job.prompt}</p>
      </div>
      <div className="answer-label">
        <span className="mini-mark">
          <SquareTerminal size={15} />
        </span>
        <b>Tether</b>
        <span className="status">
          {labels[job.status] || job.status.replaceAll("_", " ")}
        </span>
      </div>
      <div className="answer">
        {job.summary || (live && streamed) ? (
          <Markdown source={job.summary || streamed} />
        ) : (
          <p>
            {live
              ? "Waiting for the runner…"
              : "Open the execution log to inspect this turn."}
          </p>
        )}
        {job.diffStat && job.diffStat.filesChanged > 0 && (
          <details>
            <summary>
              <GitBranch size={14} />
              {job.diffStat.filesChanged} files changed{" "}
              <span>
                +{job.diffStat.insertions} / -{job.diffStat.deletions}
              </span>
            </summary>
            <pre>
              {[job.branch, job.diffStat.patchPreview]
                .filter(Boolean)
                .join("\n")}
            </pre>
          </details>
        )}
        <div className="turn-actions">
          <button
            aria-expanded={expanded}
            onClick={() => setExpanded(!expanded)}
          >
            Execution log <ChevronDown size={13} />
          </button>
          {job.localPreviewUrl && (
            <a href={job.localPreviewUrl} target="_blank" rel="noreferrer">
              Local preview <ArrowUpRight size={13} />
            </a>
          )}
          {job.previewUrl && job.previewUrl !== job.localPreviewUrl && (
            <a href={job.previewUrl} target="_blank" rel="noreferrer">
              Remote preview <ArrowUpRight size={13} />
            </a>
          )}
          {["queued", "preparing", "running"].includes(job.status) && (
            <button
              disabled={pending || job.cancelRequested}
              onClick={() => act(() => requestJobCancel(job.id))}
            >
              {job.cancelRequested ? "Cancel requested" : "Cancel run"}
            </button>
          )}
          {job.status === "awaiting_approval" &&
            !job.approval?.decidedAt &&
            [true, false].map((granted) => (
              <button
                disabled={pending}
                key={String(granted)}
                onClick={() =>
                  act(() =>
                    decideJobApproval(
                      job.id,
                      job.approval?.requested || "push",
                      granted,
                    ),
                  )
                }
              >
                {granted ? "Approve push" : "Keep local"}
              </button>
            ))}
        </div>
        {expanded && (
          <pre>{logs.map((l) => l.text).join("\n") || "No events yet."}</pre>
        )}
        {error && <p role="alert">{error}</p>}
      </div>
    </article>
  );
}
