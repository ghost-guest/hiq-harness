/*
 * Cache only the static phone shell. Session data and WebSocket frames must
 * always come from the live HIQ gateway; caching them would show stale
 * approvals or replay an old assistant turn.
 *
 * The cache key changes with the gateway release so an upgrade cannot leave a
 * phone running the previous client indefinitely.
 */
const CACHE = "hiq-mobile-v2";
const SHELL = [
  "/",
  "/app.css",
  "/app.js",
  "/vendor/pico.min.css",
  "/manifest.webmanifest",
  "/icon-192.png",
  "/icon-512.png",
];

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(SHELL)));
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))),
      ),
  );
  self.clients.claim();
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/admin/")) return;
  if (url.pathname === "/ws" || url.pathname === "/mobile-ws") return;
  event.respondWith(
    caches.match(request).then((cached) => {
      if (cached) return cached;
      return fetch(request).then((response) => {
        if (!response.ok) return response;
        const copy = response.clone();
        caches.open(CACHE).then((cache) => cache.put(request, copy));
        return response;
      });
    }),
  );
});
