"use client";

import { useEffect, useState } from "react";
import { onAuthStateChanged, User } from "firebase/auth";
import {
  collection,
  limit,
  onSnapshot,
  orderBy,
  query,
  where,
} from "firebase/firestore";
import { auth, db, Device, explain, Job } from "@/lib/firebase";

/** `undefined` until Firebase knows whether someone is signed in. */
export function useUser() {
  const [user, setUser] = useState<User | null | undefined>(undefined);
  useEffect(
    () =>
      onAuthStateChanged(auth, (next) => {
        // Earlier versions signed everyone in anonymously. Those accounts have no access now.
        if (next?.isAnonymous) auth.signOut();
        else setUser(next);
      }),
    [],
  );
  return user;
}

export function useTether(uid: string) {
  const [jobs, setJobs] = useState<Job[]>();
  const [devices, setDevices] = useState<Device[]>();
  const [error, setError] = useState("");
  const [offline, setOffline] = useState(false);

  useEffect(() => {
    const fail = (e: unknown) => setError(explain(e));
    const mine = where("ownerUid", "==", uid);
    const stopJobs = onSnapshot(
      query(
        collection(db, "jobs"),
        mine,
        orderBy("createdAt", "desc"),
        limit(200),
      ),
      (snap) => {
        setError("");
        setJobs(
          snap.docs.map(
            (d) =>
              ({
                ...d.data({ serverTimestamps: "estimate" }),
                id: d.id,
              }) as Job,
          ),
        );
      },
      fail,
    );
    const stopDevices = onSnapshot(
      query(collection(db, "devices"), mine),
      // Also report reconnecting when the result itself stays the same.
      { includeMetadataChanges: true },
      (snap) => {
        // Without a connection Firestore reports "nothing saved", which is not "not paired".
        const unknown = snap.empty && snap.metadata.fromCache;
        setOffline(unknown);
        if (unknown) return;
        setDevices(
          snap.docs.map((d) => {
            const data = d.data();
            return {
              ...data,
              id: d.id,
              projects: Array.isArray(data.projects) ? data.projects : [],
            } as Device;
          }),
        );
      },
      fail,
    );
    return () => {
      stopJobs();
      stopDevices();
    };
  }, [uid]);
  return { jobs, devices, error, offline };
}

/** The current time, refreshed so that "online" and elapsed times stay true. */
export function useNow(every: number) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), every);
    return () => clearInterval(timer);
  }, [every]);
  return now;
}
