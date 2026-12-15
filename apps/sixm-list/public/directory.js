export function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

export const occupancy = (s) => Number.isInteger(s.player_count)
  ? Math.max(s.players.length, Math.min(s.max_players, s.player_count))
  : s.players.length;

export function monogram(server) {
  const words = server.name.match(/[\p{L}\p{N}]+/gu) || [];
  const initials = words.slice(0, 2).map((word) => [...word][0]).join("").toUpperCase();
  const node = element("span", "monogram", initials || "·");
  node.dataset.tone = String(parseInt(server.key.slice(0, 2), 16) % 4);
  node.setAttribute("aria-hidden", "true");
  return node;
}

// Keep both views current while visible, with at most one request in flight.
export function watchDirectory(onList, onError) {
  const interval = 15_000;
  let started = -Infinity;
  let pending = false;
  let timer;
  function schedule() {
    clearTimeout(timer);
    if (!document.hidden && !pending) {
      timer = setTimeout(refresh, Math.max(0, interval - (performance.now() - started)));
    }
  }
  async function refresh() {
    if (pending || document.hidden) return;
    clearTimeout(timer);
    pending = true;
    started = performance.now();
    let listings;
    try {
      const response = await fetch("/api/servers", { cache: "no-store", signal: AbortSignal.timeout(12_000) });
      if (!response.ok) throw new Error("Directory unavailable");
      const data = await response.json();
      if (!Array.isArray(data?.servers)) throw new Error("Invalid server list");
      listings = data.servers;
    } catch {
      onError();
    } finally {
      pending = false;
      schedule();
    }
    if (listings) onList(listings);
  }
  document.addEventListener("visibilitychange", schedule);
  schedule();
  return refresh;
}
