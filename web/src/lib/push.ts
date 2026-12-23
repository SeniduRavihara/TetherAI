import { doc, serverTimestamp, setDoc } from "firebase/firestore";
import { getMessaging, getToken, isSupported } from "firebase/messaging";
import { app, db } from "./firebase";

const vapidKey = process.env.NEXT_PUBLIC_FIREBASE_VAPID_KEY;

/** Whether to offer notifications: configured, supported, and not already answered. */
export async function canAskForPush() {
  return (
    !!vapidKey &&
    "Notification" in window &&
    Notification.permission === "default" &&
    (await isSupported())
  );
}

/** Stores this phone's address. Call again at each start, because addresses change. */
export async function registerPush(uid: string) {
  if (!vapidKey || !(await isSupported())) return;
  if ((await Notification.requestPermission()) !== "granted") return;
  const token = await getToken(getMessaging(app), {
    vapidKey,
    serviceWorkerRegistration: await navigator.serviceWorker.ready,
  });
  let id = localStorage.getItem("tether.phone");
  if (!id) localStorage.setItem("tether.phone", (id = crypto.randomUUID()));
  await setDoc(doc(db, "users", uid, "tokens", id), {
    token,
    updatedAt: serverTimestamp(),
  });
}
