"use client";

import React, { useState, useEffect } from "react";
import {
  auth,
  db,
  createJob,
  requestJobCancel,
  decideJobApproval,
  JobData,
  LogData,
} from "@/lib/firebase";
import {
  signInAnonymously,
  onAuthStateChanged,
  User,
} from "firebase/auth";
import {
  collection,
  query,
  where,
  orderBy,
  onSnapshot,
  doc,
} from "firebase/firestore";
import {
  Terminal,
  Send,
  Shield,
  Clock,
  CheckCircle2,
  AlertCircle,
  ExternalLink,
  ChevronRight,
  GitBranch,
  RefreshCw,
  XCircle,
  Sliders,
  Smartphone,
  Cpu,
} from "lucide-react";

export default function Home() {
  const [user, setUser] = useState<User | null>(null);
  const [activeTab, setActiveTab] = useState<"new" | "jobs" | "device">("new");
  const [targetProject, setTargetProject] = useState("test-repo");
  const [prompt, setPrompt] = useState("");
  const [effort, setEffort] = useState("medium");
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [jobs, setJobs] = useState<JobData[]>([]);
  const [selectedJobId, setSelectedJobId] = useState<string | null>(null);
  const [jobLogs, setJobLogs] = useState<LogData[]>([]);

  // 1. Auth Listener
  useEffect(() => {
    const unsub = onAuthStateChanged(auth, async (currentUser) => {
      if (currentUser) {
        setUser(currentUser);
      } else {
        try {
          const cred = await signInAnonymously(auth);
          setUser(cred.user);
        } catch (e) {
          console.error("Auth error", e);
        }
      }
    });
    return () => unsub();
  }, []);

  // 2. Real-time Jobs Listener
  useEffect(() => {
    if (!user) return;

    const jobsRef = collection(db, "jobs");
    const q = query(
      jobsRef,
      where("ownerUid", "==", user.uid),
      orderBy("createdAt", "desc")
    );

    const unsub = onSnapshot(
      q,
      (snapshot) => {
        const loaded: JobData[] = [];
        snapshot.forEach((d) => {
          loaded.push({ id: d.id, ...(d.data() as any) });
        });
        setJobs(loaded);
        if (loaded.length > 0 && !selectedJobId) {
          setSelectedJobId(loaded[0].id || null);
        }
      },
      (error) => {
        console.error("Jobs snapshot error:", error);
      }
    );

    return () => unsub();
  }, [user]);

  // 3. Real-time Logs Listener for selected job
  useEffect(() => {
    if (!selectedJobId) return;

    const logsRef = collection(db, "jobs", selectedJobId, "logs");
    const q = query(logsRef, orderBy("seq", "asc"));

    const unsub = onSnapshot(
      q,
      (snapshot) => {
        const logs: LogData[] = [];
        snapshot.forEach((d) => {
          logs.push(d.data() as LogData);
        });
        setJobLogs(logs);
      },
      (err) => {
        console.warn("Logs snapshot notice:", err);
      }
    );

    return () => unsub();
  }, [selectedJobId]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!user || !prompt.trim() || isSubmitting) return;

    try {
      setIsSubmitting(true);
      const docRef = await createJob(user.uid, "fedora-workstation", targetProject, prompt.trim(), {
        effort,
      });
      setPrompt("");
      setSelectedJobId(docRef.id);
      setActiveTab("jobs");
    } catch (err) {
      alert("Failed to create job: " + (err as Error).message);
    } finally {
      setIsSubmitting(false);
    }
  };

  const selectedJob = jobs.find((j) => j.id === selectedJobId);

  return (
    <main className="max-w-md mx-auto min-h-screen flex flex-col pb-20 select-none">
      {/* Header Bar */}
      <header className="sticky top-0 z-20 bg-[#0d121f]/90 backdrop-blur-md border-b border-[#1e293b] px-4 py-3 flex items-center justify-between">
        <div className="flex items-center space-x-2">
          <div className="w-8 h-8 rounded-lg bg-sky-600 flex items-center justify-center font-bold text-white shadow-lg shadow-sky-600/30">
            ⚡
          </div>
          <div>
            <h1 className="font-extrabold text-sm tracking-wide text-white">TETHER</h1>
            <p className="text-[10px] text-sky-400 font-medium">Linux Agent Relay</p>
          </div>
        </div>

        <div className="flex items-center space-x-2 bg-[#111827] px-2.5 py-1 rounded-full border border-[#1f2937]">
          <span className="w-2 h-2 rounded-full bg-emerald-400 animate-pulse"></span>
          <span className="text-[11px] font-medium text-slate-300">fedora-workstation</span>
        </div>
      </header>

      {/* Main Tab Content */}
      <div className="flex-1 p-4">
        {/* NEW TASK TAB */}
        {activeTab === "new" && (
          <div className="space-y-4">
            <div className="bg-[#111827] border border-[#1f2937] rounded-2xl p-4 shadow-xl">
              <h2 className="text-sm font-semibold text-slate-200 mb-1 flex items-center gap-1.5">
                <Send className="w-4 h-4 text-sky-400" /> Dispatch Remote Instruction
              </h2>
              <p className="text-xs text-slate-400 mb-3">
                Executes inside a throwaway Bubblewrap sandbox on your Linux workstation.
              </p>

              <form onSubmit={handleSubmit} className="space-y-3">
                <div>
                  <label className="block text-[11px] font-semibold text-slate-400 uppercase tracking-wider mb-1">
                    Target Project
                  </label>
                  <div className="grid grid-cols-2 gap-2">
                    {["test-repo", "srilankabusiness.lk", "construction.lk"].map((proj) => (
                      <button
                        key={proj}
                        type="button"
                        onClick={() => setTargetProject(proj)}
                        className={`text-xs px-3 py-2 rounded-lg font-medium transition-all text-left truncate ${
                          targetProject === proj
                            ? "bg-sky-600 text-white shadow-md shadow-sky-600/20"
                            : "bg-[#1e293b] text-slate-300 hover:bg-[#334155]"
                        }`}
                      >
                        {proj}
                      </button>
                    ))}
                  </div>
                </div>

                <div>
                  <label className="block text-[11px] font-semibold text-slate-400 uppercase tracking-wider mb-1">
                    Thinking Effort
                  </label>
                  <div className="grid grid-cols-3 gap-2">
                    {["low", "medium", "high"].map((lvl) => (
                      <button
                        key={lvl}
                        type="button"
                        onClick={() => setEffort(lvl)}
                        className={`text-xs capitalize py-1.5 rounded-lg font-medium transition-all text-center ${
                          effort === lvl
                            ? "bg-slate-700 text-sky-300 border border-sky-500/30"
                            : "bg-[#1e293b] text-slate-400"
                        }`}
                      >
                        {lvl}
                      </button>
                    ))}
                  </div>
                </div>

                <div>
                  <label className="block text-[11px] font-semibold text-slate-400 uppercase tracking-wider mb-1">
                    Instruction Prompt
                  </label>
                  <textarea
                    rows={4}
                    value={prompt}
                    onChange={(e) => setPrompt(e.target.value)}
                    placeholder="e.g. Make the header sticky and change the CTA button background to blue..."
                    className="w-full bg-[#080c14] border border-[#1f2937] rounded-xl p-3 text-sm text-slate-100 placeholder:text-slate-600 focus:outline-none focus:border-sky-500 focus:ring-1 focus:ring-sky-500 resize-none transition-all"
                    required
                  />
                </div>

                <button
                  type="submit"
                  disabled={isSubmitting || !prompt.trim()}
                  className="w-full bg-sky-600 hover:bg-sky-500 disabled:opacity-50 text-white font-semibold py-3 rounded-xl text-sm transition-all shadow-lg shadow-sky-600/30 flex items-center justify-center gap-2"
                >
                  {isSubmitting ? (
                    <RefreshCw className="w-4 h-4 animate-spin" />
                  ) : (
                    <Send className="w-4 h-4" />
                  )}
                  {isSubmitting ? "Dispatching..." : "Run in Sandbox"}
                </button>
              </form>
            </div>

            {/* Quick Presets */}
            <div className="bg-[#111827]/60 border border-[#1f2937] rounded-xl p-3">
              <span className="text-[11px] font-medium text-slate-400 uppercase tracking-wider block mb-2">
                Quick Prompts
              </span>
              <div className="flex flex-col gap-1.5">
                {[
                  "In index.html, update the nav background to '#2563eb'",
                  "Run tests and summarize any failing checks",
                  "Format code according to project style guidelines",
                ].map((txt, idx) => (
                  <button
                    key={idx}
                    onClick={() => setPrompt(txt)}
                    className="text-xs text-left bg-[#1e293b]/60 hover:bg-[#1e293b] text-slate-300 p-2 rounded-lg truncate"
                  >
                    "{txt}"
                  </button>
                ))}
              </div>
            </div>
          </div>
        )}

        {/* JOBS & LIVE RUNNER TAB */}
        {activeTab === "jobs" && (
          <div className="space-y-4">
            {jobs.length === 0 ? (
              <div className="text-center py-16 bg-[#111827] border border-[#1f2937] rounded-2xl p-6">
                <Clock className="w-8 h-8 text-slate-600 mx-auto mb-2" />
                <p className="text-sm font-medium text-slate-400">No jobs dispatched yet</p>
                <button
                  onClick={() => setActiveTab("new")}
                  className="mt-3 text-xs text-sky-400 hover:underline"
                >
                  Create your first task
                </button>
              </div>
            ) : (
              <>
                {/* Horizontal Job Selector Pill List */}
                <div className="flex space-x-2 overflow-x-auto pb-1 scrollbar-none">
                  {jobs.map((j) => (
                    <button
                      key={j.id}
                      onClick={() => setSelectedJobId(j.id || null)}
                      className={`flex-shrink-0 px-3 py-1.5 rounded-full text-xs font-medium border transition-all ${
                        selectedJobId === j.id
                          ? "bg-sky-600 text-white border-sky-500 shadow-md"
                          : "bg-[#111827] text-slate-400 border-[#1f2937]"
                      }`}
                    >
                      {j.status === "succeeded" && "✅ "}
                      {j.status === "running" && "⚙️ "}
                      {j.status === "queued" && "⏳ "}
                      {j.status === "awaiting_approval" && "✋ "}
                      {j.status === "failed" && "❌ "}
                      {j.projectId}
                    </button>
                  ))}
                </div>

                {/* Selected Job Card */}
                {selectedJob && (
                  <div className="bg-[#111827] border border-[#1f2937] rounded-2xl p-4 space-y-3">
                    <div className="flex items-center justify-between">
                      <span className="text-[11px] font-mono text-slate-500">
                        ID: {selectedJob.id?.slice(0, 8)}
                      </span>
                      <span
                        className={`text-[11px] font-bold px-2 py-0.5 rounded-full uppercase ${
                          selectedJob.status === "succeeded"
                            ? "bg-emerald-950 text-emerald-400 border border-emerald-800"
                            : selectedJob.status === "running"
                            ? "bg-sky-950 text-sky-400 border border-sky-800 animate-pulse"
                            : selectedJob.status === "awaiting_approval"
                            ? "bg-amber-950 text-amber-400 border border-amber-800"
                            : "bg-slate-800 text-slate-300"
                        }`}
                      >
                        {selectedJob.status.replace("_", " ")}
                      </span>
                    </div>

                    <p className="text-sm font-semibold text-slate-100">{selectedJob.prompt}</p>

                    {/* Diff & Commit Information */}
                    {selectedJob.diffStat && (
                      <div className="bg-[#090d16] border border-[#1f2937] rounded-xl p-2.5 text-xs">
                        <div className="flex items-center justify-between mb-1">
                          <span className="text-slate-400 flex items-center gap-1 font-mono">
                            <GitBranch className="w-3.5 h-3.5 text-sky-400" />
                            {selectedJob.branch}
                          </span>
                          <span className="font-semibold text-sky-400">
                            +{selectedJob.diffStat.insertions} / -{selectedJob.diffStat.deletions}
                          </span>
                        </div>
                        {selectedJob.diffStat.patchPreview && (
                          <pre className="text-[10px] text-slate-400 font-mono overflow-x-auto bg-[#080c14] p-1.5 rounded mt-1">
                            {selectedJob.diffStat.patchPreview}
                          </pre>
                        )}
                      </div>
                    )}

                    {/* APPROVAL GATE CARD */}
                    {selectedJob.status === "awaiting_approval" && (
                      <div className="bg-amber-950/40 border border-amber-500/40 rounded-xl p-3 space-y-2">
                        <div className="flex items-center gap-2 text-amber-300 text-xs font-semibold">
                          <AlertCircle className="w-4 h-4" /> Approval Required to Publish
                        </div>
                        <p className="text-[11px] text-slate-300">
                          The agent has completed changes in the sandbox. Would you like to push the
                          branch to remote?
                        </p>
                        <div className="grid grid-cols-2 gap-2 pt-1">
                          <button
                            onClick={() =>
                              decideJobApproval(selectedJob.id!, selectedJob.approval?.requested || "push", true)
                            }
                            className="bg-emerald-600 hover:bg-emerald-500 text-white font-semibold py-2 rounded-lg text-xs"
                          >
                            Approve & Push
                          </button>
                          <button
                            onClick={() =>
                              decideJobApproval(selectedJob.id!, selectedJob.approval?.requested || "push", false)
                            }
                            className="bg-rose-900/60 hover:bg-rose-800 text-rose-200 font-semibold py-2 rounded-lg text-xs"
                          >
                            Reject Changes
                          </button>
                        </div>
                      </div>
                    )}

                    {/* Preview Link */}
                    {selectedJob.previewUrl && (
                      <a
                        href={selectedJob.previewUrl}
                        target="_blank"
                        rel="noreferrer"
                        className="flex items-center justify-center gap-2 bg-sky-950/60 hover:bg-sky-900 border border-sky-800 text-sky-300 font-semibold py-2 rounded-xl text-xs w-full transition-all"
                      >
                        <ExternalLink className="w-3.5 h-3.5" /> Open Tailscale Preview
                      </a>
                    )}

                    {/* Live Streaming Logs Box */}
                    <div className="space-y-1.5">
                      <div className="flex items-center justify-between text-xs text-slate-400 font-medium">
                        <span className="flex items-center gap-1 font-mono">
                          <Terminal className="w-3.5 h-3.5" /> Live Sandbox Stream
                        </span>
                        <span className="text-[10px] text-slate-500">
                          {jobLogs.length} events
                        </span>
                      </div>
                      <div className="h-44 bg-[#080c14] border border-[#1f2937] rounded-xl p-2.5 overflow-y-auto font-mono text-[11px] space-y-1 text-slate-300">
                        {jobLogs.length === 0 ? (
                          <div className="text-slate-600 italic">Waiting for events from runner...</div>
                        ) : (
                          jobLogs.map((l, i) => (
                            <div key={i} className="leading-tight">
                              {l.kind === "tool" && (
                                <span className="text-sky-400 font-semibold">[TOOL] {l.toolName}: </span>
                              )}
                              {l.kind === "error" && (
                                <span className="text-rose-400 font-semibold">[ERR] </span>
                              )}
                              <span>{l.text}</span>
                            </div>
                          ))
                        )}
                      </div>
                    </div>

                    {/* Cancel Action */}
                    {(selectedJob.status === "queued" || selectedJob.status === "running") && (
                      <button
                        onClick={() => requestJobCancel(selectedJob.id!)}
                        className="text-xs text-rose-400 hover:text-rose-300 flex items-center justify-center gap-1 w-full pt-1"
                      >
                        <XCircle className="w-3.5 h-3.5" /> Cancel Execution
                      </button>
                    )}
                  </div>
                )}
              </>
            )}
          </div>
        )}

        {/* DEVICE STATUS TAB */}
        {activeTab === "device" && (
          <div className="space-y-4">
            <div className="bg-[#111827] border border-[#1f2937] rounded-2xl p-4 space-y-3">
              <h2 className="text-sm font-semibold text-slate-200 flex items-center gap-2">
                <Cpu className="w-4 h-4 text-emerald-400" /> Host Machine Details
              </h2>
              <div className="text-xs space-y-2 text-slate-300">
                <div className="flex justify-between py-1 border-b border-[#1f2937]">
                  <span className="text-slate-400">Device ID</span>
                  <span className="font-mono">fedora-workstation</span>
                </div>
                <div className="flex justify-between py-1 border-b border-[#1f2937]">
                  <span className="text-slate-400">Antigravity CLI</span>
                  <span>v1.5.11 (Active)</span>
                </div>
                <div className="flex justify-between py-1 border-b border-[#1f2937]">
                  <span className="text-slate-400">Isolation Mode</span>
                  <span className="text-emerald-400 font-medium">bwrap + cgroups</span>
                </div>
                <div className="flex justify-between py-1 border-b border-[#1f2937]">
                  <span className="text-slate-400">Auth Bridge</span>
                  <span>D-Bus Session Bus</span>
                </div>
                <div className="flex justify-between py-1">
                  <span className="text-slate-400">Firebase Project</span>
                  <span className="font-mono">tetherai-d4dfd</span>
                </div>
              </div>
            </div>

            <div className="bg-[#111827] border border-[#1f2937] rounded-2xl p-4 space-y-2">
              <h3 className="text-xs font-semibold text-slate-300 flex items-center gap-1.5">
                <Shield className="w-3.5 h-3.5 text-sky-400" /> Security Guarantees
              </h3>
              <p className="text-xs text-slate-400 leading-relaxed">
                Every remote run is locked in an ephemeral Linux container. Your home files, SSH
                keys, and production branches are protected. Branch publishing only happens upon your
                explicit tap in this app.
              </p>
            </div>
          </div>
        )}
      </div>

      {/* Sticky Bottom Tab Bar */}
      <nav className="fixed bottom-0 left-0 right-0 max-w-md mx-auto bg-[#0d121f]/95 backdrop-blur-md border-t border-[#1e293b] px-6 py-2.5 flex justify-between items-center z-30">
        <button
          onClick={() => setActiveTab("new")}
          className={`flex flex-col items-center gap-1 transition-all ${
            activeTab === "new" ? "text-sky-400" : "text-slate-500 hover:text-slate-300"
          }`}
        >
          <Send className="w-5 h-5" />
          <span className="text-[10px] font-semibold">New Task</span>
        </button>

        <button
          onClick={() => setActiveTab("jobs")}
          className={`flex flex-col items-center gap-1 transition-all relative ${
            activeTab === "jobs" ? "text-sky-400" : "text-slate-500 hover:text-slate-300"
          }`}
        >
          <Terminal className="w-5 h-5" />
          <span className="text-[10px] font-semibold">Jobs & Logs</span>
          {jobs.some((j) => j.status === "running" || j.status === "awaiting_approval") && (
            <span className="absolute -top-1 right-2 w-2 h-2 rounded-full bg-sky-400 animate-ping"></span>
          )}
        </button>

        <button
          onClick={() => setActiveTab("device")}
          className={`flex flex-col items-center gap-1 transition-all ${
            activeTab === "device" ? "text-sky-400" : "text-slate-500 hover:text-slate-300"
          }`}
        >
          <Cpu className="w-5 h-5" />
          <span className="text-[10px] font-semibold">Device</span>
        </button>
      </nav>
    </main>
  );
}
