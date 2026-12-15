import { element, monogram, occupancy, watchDirectory } from "./directory.js";

// Keep in step with larp-net's protocol version.
const PROTOCOL = 11;
const byId = (id) => document.getElementById(id);
const chosenTags = new Set();
const cards = new Map();
let servers = [];
let received = false;
let failed = false;
let toastTimer;
let previousOptions = "";

const joinLink = (s) => `sixm://join/${encodeURIComponent(s.join)}?fp=${s.fingerprint}`;
const command = (s) => `mod sixm join ${s.join} ${s.fingerprint}`;

function toast(message) {
  clearTimeout(toastTimer);
  byId("toast").textContent = message;
  toastTimer = setTimeout(() => { byId("toast").textContent = ""; }, 3000);
}

function serverCard(s) {
  const card = element("article", "server");
  card.dataset.key = s.key;
  const head = element("div", "server-head");
  const info = element("div");
  info.append(element("h3", "", s.name));
  if (s.description) info.append(element("p", "desc", s.description));
  const badges = element("div", "badges");
  badges.append(element("span", "badge protocol", `Protocol ${s.version}`));
  for (const tag of s.tags) badges.append(element("span", "badge", tag));
  info.append(badges);
  if (s.version !== PROTOCOL) {
    info.append(element("div", "warn", `Requires a protocol ${s.version} game. Current release uses ${PROTOCOL}.`));
  }

  const count = occupancy(s);
  const population = element("div", "count");
  const bar = element("span", "bar");
  const fill = element("i");
  fill.style.width = `${s.max_players > 0 ? Math.min(100, 100 * count / s.max_players) : 0}%`;
  bar.setAttribute("aria-hidden", "true");
  bar.append(fill);
  population.append(element("small", "", count >= s.max_players ? "Full" : "Players"),
    element("strong", "", `${count}/${s.max_players}`), bar);

  const actions = element("div", "actions");
  const join = element("a", "button primary", "Join");
  join.href = joinLink(s);
  const copy = element("button", "button secondary", "Copy command");
  copy.type = "button";
  actions.append(copy, join);
  head.append(monogram(s), info, population);

  const details = element("details");
  const fields = element("dl");
  const field = (label, value, code = false) => {
    const item = element("dd");
    item.append(element(code ? "code" : "span", "", value));
    fields.append(element("dt", "", label), item);
    return item;
  };
  const more = count - s.players.length;
  const names = s.players.join(", ");
  field("Players", names ? names + (more ? ` +${more} more` : "") : more ? "Names unavailable" : "No players yet");
  field("Online since", new Date(s.since * 1000).toLocaleString());
  field("Certificate", s.fingerprint, true);
  const manual = field("Command", command(s), true);
  const summary = element("summary", "", "Player roster");
  const caret = element("i", "disclosure");
  caret.setAttribute("aria-hidden", "true");
  summary.append(caret);
  details.append(summary, fields);
  copy.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(command(s));
      toast("Join command copied");
    } catch {
      details.open = true;
      const range = document.createRange();
      range.selectNodeContents(manual);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      toast("Select Copy to copy the highlighted command");
    }
  });
  const foot = element("div", "server-foot");
  foot.append(details, actions);
  card.append(head, foot);
  return card;
}

function filteredServers() {
  const query = byId("search").value.trim().toLowerCase();
  const protocol = byId("protocol").value;
  const order = byId("sort").value;
  return servers.filter((s) =>
    (!query || [s.name, s.description, ...s.tags, ...s.players].some((t) => t.toLowerCase().includes(query))) &&
    (!protocol || String(s.version) === protocol) &&
    (!byId("hideFull").checked || occupancy(s) < s.max_players) &&
    (!byId("hideEmpty").checked || occupancy(s) > 0) &&
    [...chosenTags].every((tag) => s.tags.includes(tag))
  ).sort((a, b) => {
    const name = a.name.localeCompare(b.name);
    switch (order) {
      case "az": return name;
      case "za": return -name;
      case "old": return a.since - b.since || name;
      case "new": return b.since - a.since || name;
      case "least": return occupancy(a) - occupancy(b) || name;
      default: return occupancy(b) - occupancy(a) || name;
    }
  });
}

function updateOptions() {
  const tags = [...new Set(servers.flatMap((s) => s.tags))].sort();
  const versions = [...new Set(servers.map((s) => s.version))].sort((a, b) => b - a);
  const signature = JSON.stringify([tags, versions]);
  if (signature === previousOptions) return;
  previousOptions = signature;
  for (const tag of chosenTags) if (!tags.includes(tag)) chosenTags.delete(tag);
  byId("tag-field").hidden = tags.length === 0;
  byId("tags").replaceChildren(...tags.map((tag) => {
    const button = element("button", "tag", tag);
    button.type = "button";
    button.setAttribute("aria-pressed", String(chosenTags.has(tag)));
    button.addEventListener("click", () => {
      if (chosenTags.has(tag)) chosenTags.delete(tag);
      else chosenTags.add(tag);
      button.setAttribute("aria-pressed", String(chosenTags.has(tag)));
      render();
    });
    return button;
  }));
  const protocol = byId("protocol");
  const selected = protocol.value;
  protocol.replaceChildren(new Option("All protocols", ""), ...versions.map((v) => element("option", "", v)));
  if (versions.some((v) => String(v) === selected)) protocol.value = selected;
}

function resetFilters() {
  byId("filters").reset();
  chosenTags.clear();
  for (const button of byId("tags").children) button.setAttribute("aria-pressed", "false");
  byId("search").focus();
  render();
}

function render() {
  const list = byId("list");
  const rows = filteredServers();
  if (received) {
    const players = servers.reduce((sum, s) => sum + occupancy(s), 0);
    byId("server-count").textContent = servers.length;
    byId("player-count").textContent = players;
    byId("totals").textContent = rows.length === servers.length ? `(${rows.length})` : `(${rows.length} of ${servers.length})`;
  }
  if (!rows.length) {
    const state = element("div", "state");
    const rack = element("span", "rack");
    rack.setAttribute("aria-hidden", "true");
    state.append(rack);
    if (servers.length) {
      const clear = element("button", "button secondary", "Clear filters");
      clear.type = "button";
      clear.addEventListener("click", resetFilters);
      state.append(element("h3", "", "No matching servers"), element("p", "", "Try another search or clear your filters."), clear);
    } else if (failed) {
      state.append(element("h3", "", "Directory unavailable"), element("p", "", "Retry the connection or wait for the next refresh."));
    } else {
      state.append(element("h3", "", received ? "No servers online" : "Looking for servers…"));
      if (received) state.append(element("p", "", "Public servers appear here when their hosts list them."));
    }
    list.replaceChildren(state);
    return;
  }
  // Leave stable cards in place when a heartbeat only changes its timestamp.
  const focused = document.activeElement;
  const focusedKey = focused.closest(".server")?.dataset.key;
  const nodes = rows.map((s) => {
    const signature = JSON.stringify([s.name, s.description, s.tags, s.version, s.since, s.players,
      occupancy(s), s.max_players, s.join, s.fingerprint]);
    let entry = cards.get(s.key);
    if (entry?.signature !== signature) {
      const node = serverCard(s);
      node.querySelector("details").open = entry?.node.querySelector("details").open ?? false;
      entry = { signature, node };
      cards.set(s.key, entry);
    }
    return entry.node;
  });
  const visible = new Set(nodes);
  for (const node of [...list.children]) if (!visible.has(node)) node.remove();
  nodes.forEach((node, i) => {
    if (list.children[i] !== node) list.insertBefore(node, list.children[i] ?? null);
  });
  // A changed or reordered listing should keep its keyboard user's place.
  if (focusedKey && document.activeElement !== focused) {
    const card = cards.get(focusedKey)?.node;
    if (card?.isConnected) card.querySelector(focused.localName)?.focus({ preventScroll: true });
  }
}

const refresh = watchDirectory((listings) => {
  servers = listings;
  const keys = new Set(servers.map((s) => s.key));
  for (const key of cards.keys()) if (!keys.has(key)) cards.delete(key);
  received = true;
  failed = false;
  byId("sync").hidden = true;
  updateOptions();
  render();
}, () => {
  failed = true;
  byId("sync").hidden = false;
  byId("status").textContent = received ? "Refresh failed · last list" : "Connection failed";
  byId("lamp").className = "lamp error";
  byId("retry").hidden = false;
  render();
});

const compact = matchMedia("(max-width: 700px)");
function sizeFilters() {
  byId("filter-panel").open = !compact.matches;
}
sizeFilters();
compact.addEventListener("change", sizeFilters);
byId("filters").addEventListener("submit", (event) => event.preventDefault());
byId("filters").addEventListener("input", render);
byId("reset-filters").addEventListener("click", resetFilters);
byId("retry").addEventListener("click", refresh);
