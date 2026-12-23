// Run with `npm run test:rules`. Uses the local emulator, never the live project.
import { readFileSync } from "node:fs";
import { after, before, beforeEach, test } from "node:test";
import {
  assertFails,
  assertSucceeds,
  initializeTestEnvironment,
} from "@firebase/rules-unit-testing";
import {
  collection,
  deleteDoc,
  doc,
  getDoc,
  getDocs,
  query,
  serverTimestamp,
  setDoc,
  updateDoc,
  where,
} from "firebase/firestore";

let env;
const google = { firebase: { sign_in_provider: "google.com" } };
const as = (uid, claims = google) => env.authenticatedContext(uid, claims).firestore();
const job = (extra = {}) => ({
  ownerUid: "owner",
  deviceId: "laptop",
  projectId: "app",
  prompt: "Fix it",
  options: { threadId: "new", turn: 1, effort: "medium" },
  status: "queued",
  createdAt: serverTimestamp(),
  cancelRequested: false,
  ...extra,
});
const approve = (granted = true) => ({
  approval: { requested: "push", granted, decidedAt: serverTimestamp() },
});

before(async () => {
  env = await initializeTestEnvironment({
    projectId: "demo-tether",
    firestore: { rules: readFileSync(new URL("../../firestore.rules", import.meta.url), "utf8") },
  });
});
after(() => env.cleanup());
beforeEach(async () => {
  await env.clearFirestore();
  await env.withSecurityRulesDisabled(async (admin) => {
    const db = admin.firestore();
    await setDoc(doc(db, "devices/laptop"), { ownerUid: "owner" });
    await setDoc(doc(db, "devices/unpaired"), { ownerUid: "" });
    await setDoc(doc(db, "jobs/running"), { ...job(), status: "running" });
    await setDoc(doc(db, "jobs/waiting"), { ...job(), status: "awaiting_approval" });
    await setDoc(doc(db, "jobs/waiting/logs/1"), { text: "secret" });
  });
});

test("the owner can use their computer", async () => {
  const db = as("owner");
  await assertSucceeds(setDoc(doc(db, "jobs/new"), job()));
  await assertSucceeds(getDocs(query(collection(db, "jobs"), where("ownerUid", "==", "owner"))));
  await assertSucceeds(getDocs(query(collection(db, "devices"), where("ownerUid", "==", "owner"))));
  await assertSucceeds(getDocs(collection(db, "jobs/waiting/logs")));
  await assertSucceeds(updateDoc(doc(db, "jobs/running"), { cancelRequested: true }));
  await assertSucceeds(updateDoc(doc(db, "jobs/waiting"), approve()));
});

test("a stranger cannot reach someone else's computer", async () => {
  const db = as("stranger");
  await assertFails(setDoc(doc(db, "jobs/x"), job({ ownerUid: "stranger" })));
  await assertFails(setDoc(doc(db, "jobs/x"), job()));
  await assertFails(setDoc(doc(db, "jobs/x"), job({ ownerUid: "stranger", deviceId: "unpaired" })));
  await assertFails(setDoc(doc(db, "jobs/x"), job({ ownerUid: "stranger", deviceId: "missing" })));
  await assertFails(getDoc(doc(db, "devices/laptop")));
  await assertFails(getDocs(collection(db, "devices")));
  await assertFails(getDoc(doc(db, "jobs/waiting")));
  await assertFails(getDocs(collection(db, "jobs/waiting/logs")));
  await assertFails(updateDoc(doc(db, "jobs/waiting"), approve()));
});

test("anonymous and signed-out visitors get nothing", async () => {
  const anonymous = as("owner", { firebase: { sign_in_provider: "anonymous" } });
  await assertFails(setDoc(doc(anonymous, "jobs/x"), job()));
  await assertFails(getDoc(doc(anonymous, "jobs/waiting")));
  await assertFails(getDoc(doc(env.unauthenticatedContext().firestore(), "jobs/waiting")));
});

test("a job cannot approve itself or skip the queue", async () => {
  const db = as("owner");
  await assertFails(setDoc(doc(db, "jobs/x"), job(approve())));
  await assertFails(setDoc(doc(db, "jobs/x"), job({ status: "publishing" })));
  await assertFails(setDoc(doc(db, "jobs/x"), job({ prompt: "x".repeat(4001) })));
  await assertFails(setDoc(doc(db, "jobs/x"), job({ options: { threadId: "x", turn: 1, base: "evil" } })));
  await assertFails(setDoc(doc(db, "jobs/waiting"), job()));
  await assertFails(updateDoc(doc(db, "jobs/running"), approve()));
  await assertFails(updateDoc(doc(db, "jobs/waiting"), { status: "succeeded" }));
  await assertFails(deleteDoc(doc(db, "jobs/waiting")));
});

test("a decision is final", async () => {
  const db = as("owner");
  await assertSucceeds(updateDoc(doc(db, "jobs/waiting"), approve(false)));
  await assertFails(updateDoc(doc(db, "jobs/waiting"), approve(true)));
});

test("notification addresses are private", async () => {
  const token = { token: "abc", updatedAt: serverTimestamp() };
  await assertSucceeds(setDoc(doc(as("owner"), "users/owner/tokens/a"), token));
  await assertFails(setDoc(doc(as("stranger"), "users/owner/tokens/b"), token));
  await assertFails(getDoc(doc(as("stranger"), "users/owner/tokens/a")));
});
