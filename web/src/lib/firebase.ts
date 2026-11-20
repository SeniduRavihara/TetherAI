import { initializeApp, getApps, getApp } from "firebase/app";
import { getAuth } from "firebase/auth";
import {
  getFirestore,
  collection,
  doc,
  setDoc,
  updateDoc,
  serverTimestamp,
  query,
  where,
  orderBy,
  onSnapshot,
} from "firebase/firestore";

export const firebaseConfig = {
  apiKey: "AIzaSyDxtxC_giPEu3KiEGgvjeSbaXgv_qtT1gU",
  authDomain: "tetherai-d4dfd.firebaseapp.com",
  projectId: "tetherai-d4dfd",
  storageBucket: "tetherai-d4dfd.firebasestorage.app",
  messagingSenderId: "162246902986",
  appId: "1:162246902986:web:99d9f4e35e60b9feab6033",
};

// Initialize Firebase (singleton pattern)
export const app =
  getApps().length > 0 ? getApp() : initializeApp(firebaseConfig);
export const auth = getAuth(app);
export const db = getFirestore(app);

export interface JobData {
  id: string;
  resumable?: boolean;
  options?: { threadId?: string; parentJobId?: string; turn?: number };
  ownerUid: string;
  deviceId: string;
  projectId: string;
  prompt: string;
  status:
    | "queued"
    | "preparing"
    | "running"
    | "verifying"
    | "awaiting_approval"
    | "publishing"
    | "succeeded"
    | "failed"
    | "canceled"
    | "rejected"
    | "succeeded_no_push"
    | "timed_out";
  createdAt: any;
  startedAt?: any;
  finishedAt?: any;
  branch?: string;
  baseBranch?: string;
  baseCommit?: string;
  headCommit?: string;
  summary?: string;
  diffStat?: {
    filesChanged: number;
    insertions: number;
    deletions: number;
    patchPreview?: string;
  };
  previewUrl?: string;
  localPreviewUrl?: string;
  usage?: {
    inputTokens: number;
    outputTokens: number;
    thinkingTokens: number;
    totalTokens: number;
  };
  approval?: {
    requested: string;
    granted: boolean;
    decidedAt?: any;
  };
  cancelRequested?: boolean;
}

export interface LogData {
  seq: number;
  ts: any;
  kind: "text" | "tool" | "system" | "error";
  text: string;
  toolName?: string;
}

export async function createJob(
  ownerUid: string,
  deviceId: string,
  projectId: string,
  prompt: string,
  options: {
    effort: string;
    threadId?: string;
    parentJobId?: string;
    turn: number;
  },
) {
  const jobsRef = collection(db, "jobs");
  // A turn has one document address across tabs. Rules deny overwriting an existing job.
  const ref = options.threadId
    ? doc(jobsRef, `${options.threadId}-${options.turn}`)
    : doc(jobsRef);
  const threadId = options.threadId || ref.id;
  await setDoc(ref, {
    ownerUid,
    deviceId,
    projectId,
    prompt,
    options: { ...options, threadId, takeScreenshot: true, startPreview: true },
    status: "queued",
    createdAt: serverTimestamp(),
    cancelRequested: false,
  });
  return threadId;
}

export async function requestJobCancel(jobId: string) {
  const jobRef = doc(db, "jobs", jobId);
  return await updateDoc(jobRef, {
    cancelRequested: true,
  });
}

export async function decideJobApproval(
  jobId: string,
  requested: string,
  granted: boolean,
) {
  const jobRef = doc(db, "jobs", jobId);
  return await updateDoc(jobRef, {
    approval: {
      requested,
      granted,
      decidedAt: serverTimestamp(),
    },
  });
}
