// Keeps the app shell available offline and shows notifications from the daemon.
const CACHE = "tether-2";
const PATIENCE = 3000;

// Saves the page and everything it names, so that one visit is enough to open it offline.
async function saveShell() {
  const cache = await caches.open(CACHE);
  const page = await fetch("/", { cache: "no-store" });
  const html = await page.clone().text();
  const files = new Set(html.match(/\/_next\/static\/[^"'\\\s)]+/g));
  await cache.addAll([...files, "/icon.svg", "/icon-192.png", "/manifest.json"]);
  await cache.put("/", page);
}

self.addEventListener("install", (event) => {
  self.skipWaiting();
  event.waitUntil(saveShell());
});
self.addEventListener("activate", (event) =>
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  ),
);

async function load(event) {
  const { request } = event;
  const page = request.mode === "navigate";
  const saved = await caches.match(page ? "/" : request);
  // These names change with their content, so a saved copy is always the right one.
  if (saved && request.url.includes("/_next/static/")) return saved;

  const fresh = fetch(request).then(async (response) => {
    // Hosting answers unknown addresses with the page, which must not be saved as a script.
    const html = (response.headers.get("content-type") || "").includes("text/html");
    if (response.ok && page === html) {
      const cache = await caches.open(CACHE);
      await cache.put(page ? "/" : request, response.clone());
    }
    return response;
  });
  if (!saved) return fresh;
  event.waitUntil(fresh.catch(() => {}));
  // Prefer the newest version, but do not leave someone waiting on a weak connection.
  const late = new Promise((done) => setTimeout(done, PATIENCE, saved));
  return Promise.race([fresh, late]).catch(() => saved);
}

self.addEventListener("fetch", (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== location.origin) return;
  if (url.pathname.startsWith("/__/")) return; // Firebase's own pages
  event.respondWith(load(event));
});

self.addEventListener("push", (event) => {
  let data = {};
  try {
    data = event.data.json().data || {};
  } catch {}
  event.waitUntil(
    self.registration.showNotification(data.title || "Tether", {
      body: data.body || "",
      icon: "/icon-192.png",
      badge: "/icon-192.png",
      tag: data.thread,
      data,
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = "/#" + encodeURIComponent(event.notification.data?.thread || "");
  event.waitUntil(
    self.clients.matchAll({ type: "window" }).then(async (windows) => {
      if (!windows.length) return self.clients.openWindow(url);
      await windows[0].navigate(url);
      return windows[0].focus();
    }),
  );
});
