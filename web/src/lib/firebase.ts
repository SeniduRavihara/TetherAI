import { initializeApp, getApps, getApp } from "firebase/app";
import { getAuth } from "firebase/auth";
import {
  getFirestore,
  collection,
  doc,
  addDoc,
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
export const app = getApps().length > 0 ? getApp() : initializeApp(firebaseConfig);
export const auth = getAuth(app);
export const db = getFirestore(app);

export interface JobData {
  id?: string;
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
    | "rejected";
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
  options: { model?: string; effort?: string } = {}
) {
  const jobsRef = collection(db, "jobs");
  return await addDoc(jobsRef, {
    ownerUid,
    deviceId,
    projectId,
    prompt,
    options: {
      model: options.model || "",
      effort: options.effort || "medium",
      takeScreenshot: true,
      startPreview: true,
    },
    status: "queued",
    createdAt: serverTimestamp(),
    cancelRequested: false,
  });
}

export async function requestJobCancel(jobId: string) {
  const jobRef = doc(db, "jobs", jobId);
  return await updateDoc(jobRef, {
    cancelRequested: true,
  });
}

export async function decideJobApproval(jobId: string, requested: string, granted: boolean) {
  const jobRef = doc(db, "jobs", jobId);
  return await updateDoc(jobRef, {
    approval: {
      requested,
      granted,
      decidedAt: serverTimestamp(),
    },
  });
}
