import { useState } from "react";
import {
  Bell,
  Laptop,
  LogOut,
  MessageSquare,
  Plus,
  Search,
  X,
} from "lucide-react";
import { InstallButton } from "./Install";
import { auth, Device, isActive, Job } from "@/lib/firebase";

export interface Thread {
  id: string;
  title: string;
  project: string;
  last: Job;
}

function day(job: Job, now: number) {
  const time = job.createdAt?.toDate();
  if (!time) return "Today";
  const start = new Date(now).setHours(0, 0, 0, 0);
  if (time.getTime() >= start) return "Today";
  if (time.getTime() >= start - 86_400_000) return "Yesterday";
  return time.toLocaleDateString(undefined, { month: "long", year: "numeric" });
}

export function Sidebar(props: {
  open: boolean;
  close: () => void;
  threads: Thread[];
  selected: string | null;
  select: (id: string | null) => void;
  device?: Device;
  online: boolean;
  now: number;
  askPush?: () => void;
}) {
  const [filter, setFilter] = useState("");
  const words = filter.toLowerCase();
  const shown = props.threads.filter((t) =>
    `${t.title} ${t.project}`.toLowerCase().includes(words),
  );
  let heading = "";
  return (
    <>
      {props.open && (
        <button
          className="scrim"
          aria-label="Close history"
          onClick={props.close}
        />
      )}
      <aside className={props.open ? "sidebar opened" : "sidebar"}>
        <div className="brand">
          <img
            className="brand-mark"
            src="/icon.svg"
            alt=""
            width="40"
            height="38"
          />
          Tether<span>AI</span>
          <button
            className="mobile-close"
            aria-label="Close history"
            onClick={props.close}
          >
            <X size={18} />
          </button>
        </div>
        <button className="new-chat" onClick={() => props.select(null)}>
          <Plus size={17} /> New conversation
        </button>
        {props.threads.length > 5 && (
          <label className="search">
            <Search size={14} />
            <input
              type="search"
              aria-label="Search conversations"
              placeholder="Search"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
            />
          </label>
        )}
        <nav className="history" aria-label="Conversations">
          {!shown.length && (
            <p>
              {filter
                ? "No conversation matches."
                : "Your conversations will appear here."}
            </p>
          )}
          {shown.map((thread) => {
            const label = day(thread.last, props.now);
            const first = label !== heading;
            heading = label;
            const mark =
              thread.last.status === "awaiting_approval"
                ? "waiting"
                : isActive(thread.last)
                  ? "live"
                  : "";
            return (
              <div key={thread.id}>
                {first && <h2>{label}</h2>}
                <button
                  className={thread.id === props.selected ? "current" : ""}
                  aria-current={thread.id === props.selected || undefined}
                  onClick={() => props.select(thread.id)}
                >
                  {mark ? (
                    <i
                      className={`dot ${mark}`}
                      role="img"
                      aria-label={
                        mark === "live" ? "Running" : "Needs your approval"
                      }
                    />
                  ) : (
                    <MessageSquare size={15} />
                  )}
                  <span>
                    <strong>{thread.title}</strong>
                    <small>{thread.project}</small>
                  </span>
                </button>
              </div>
            );
          })}
        </nav>
        {props.askPush && (
          <button className="quiet" onClick={props.askPush}>
            <Bell size={14} /> Notify me when a task finishes
          </button>
        )}
        <InstallButton />
        <div className="machine">
          <Laptop size={20} />
          <span>
            <strong>{props.device?.id}</strong>
            <small>
              <i className={`dot ${props.online ? "ok" : "off"}`} />
              {props.online ? "Online" : "Offline"}
            </small>
          </span>
          <button
            aria-label="Sign out"
            title="Sign out"
            onClick={() => auth.signOut()}
          >
            <LogOut size={16} />
          </button>
        </div>
      </aside>
    </>
  );
}
