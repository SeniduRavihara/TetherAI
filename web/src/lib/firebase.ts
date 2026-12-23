import { getApp, getApps, initializeApp } from "firebase/app";
import {
  connectAuthEmulator,
  getAuth,
  GoogleAuthProvider,
  signInWithPopup,
} from "firebase/auth";
import {
  collection,
  connectFirestoreEmulator,
  doc,
  getFirestore,
  serverTimestamp,
  setDoc,
  Timestamp,
  updateDoc,
} from "firebase/firestore";

// These values identify the project and are public by design. firestore.rules protects the data.
const live = {
  apiKey: "AIzaSyDxtxC_giPEu3KiEGgvjeSbaXgv_qtT1gU",
  authDomain: "tetherai-d4dfd.firebaseapp.com",
  projectId: "tetherai-d4dfd",
  storageBucket: "tetherai-d4dfd.firebasestorage.app",
  messagingSenderId: "162246902986",
  appId: "1:162246902986:web:99d9f4e35e60b9feab6033",
};
export const emulated = process.env.NEXT_PUBLIC_FIREBASE_EMULATOR === "1";

const fresh = getApps().length === 0;
export const app = fresh
  ? initializeApp(emulated ? { ...live, projectId: "demo-tether" } : live)
  : getApp();
export const auth = getAuth(app);
export const db = getFirestore(app);
if (emulated && fresh) {
  connectAuthEmulator(auth, "http://127.0.0.1:9099", { disableWarnings: true });
  connectFirestoreEmulator(db, "127.0.0.1", 8085);
}

export const signIn = () => signInWithPopup(auth, new GoogleAuthProvider());

export type Status =
  | "queued"
  | "preparing"
  | "running"
  | "verifying"
  | "awaiting_approval"
  | "publishing"
  | "succeeded"
  | "succeeded_no_push"
  | "failed"
  | "canceled"
  | "rejected"
  | "timed_out";

export interface Job {
  id: string;
  ownerUid: string;
  deviceId: string;
  projectId: string;
  prompt: string;
  status: Status;
  createdAt: Timestamp | null;
  startedAt?: Timestamp;
  finishedAt?: Timestamp;
  options?: { threadId?: string; parentJobId?: string; turn?: number };
  resumable?: boolean;
  branch?: string;
  summary?: string;
  diffStat?: {
    filesChanged: number;
    insertions: number;
    deletions: number;
    patchPreview?: string;
  };
  previewUrl?: string;
  localPreviewUrl?: string;
  screenshotCount?: number;
  usage?: { totalTokens: number };
  error?: { code: string; message: string };
  approval?: { granted: boolean };
  cancelRequested?: boolean;
}

export interface Device {
  id: string;
  status: string;
  lastSeen?: Timestamp;
  projects: string[];
  version?: string;
}

export interface Log {
  seq: number;
  kind: "text" | "tool" | "system" | "error";
  text: string;
}

export interface Screenshot {
  label: string;
  dataUri: string;
}

const ACTIVE: Status[] = [
  "queued",
  "preparing",
  "running",
  "verifying",
  "publishing",
];
export const isActive = (job: Job) => ACTIVE.includes(job.status);
export const threadOf = (job: Job) => job.options?.threadId || job.id;

/** The daemon reports every 30 seconds, so a longer silence means it is unreachable. */
export const isOnline = (device: Device | undefined, now: number) =>
  !!device &&
  device.status === "online" &&
  now - (device.lastSeen?.toMillis() ?? 0) < 100_000;

export async function createJob(
  job: Pick<Job, "ownerUid" | "deviceId" | "projectId" | "prompt">,
  options: {
    effort: string;
    turn: number;
    threadId?: string;
    parentJobId?: string;
  },
) {
  const jobs = collection(db, "jobs");
  // A turn has one address across tabs, and the rules deny overwriting it.
  const ref = options.threadId
    ? doc(jobs, `${options.threadId}-${options.turn}`)
    : doc(jobs);
  const threadId = options.threadId || ref.id;
  await setDoc(ref, {
    ...job,
    options: { ...options, threadId },
    status: "queued",
    createdAt: serverTimestamp(),
    cancelRequested: false,
  });
  return threadId;
}

export const cancelJob = (id: string) =>
  updateDoc(doc(db, "jobs", id), { cancelRequested: true });

export const decideJob = (id: string, granted: boolean) =>
  updateDoc(doc(db, "jobs", id), {
    approval: { requested: "push", granted, decidedAt: serverTimestamp() },
  });

/** Turns Firebase error codes into something a person can act on. */
export function explain(error: unknown): string {
  const { code = "", message = "Something went wrong." } = (error ?? {}) as {
    code?: string;
    message?: string;
  };
  if (code.includes("permission-denied"))
    return "This account is not allowed to do that. Check that your computer is paired with it.";
  if (code.includes("unavailable") || code.includes("network"))
    return "No connection. Check your internet and try again.";
  if (code.includes("popup-blocked"))
    return "Your browser blocked the sign-in window. Allow pop-ups and try again.";
  if (code.includes("operation-not-allowed"))
    return "Google sign-in is not switched on for this Firebase project.";
  return message;
}
