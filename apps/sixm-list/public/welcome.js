import { element, monogram, occupancy, watchDirectory } from "./directory.js";

const preview = document.getElementById("preview");
const status = document.getElementById("status");
const lamp = document.getElementById("lamp");
let received = false;

watchDirectory((servers) => {
  received = true;
  status.textContent = "Live";
  lamp.className = "lamp live";
  const top = [...servers].sort((a, b) => occupancy(b) - occupancy(a) || a.name.localeCompare(b.name)).slice(0, 2);
  const rows = top.map((s) => {
    const row = element("div", "feed-row");
    const slots = element("small", "", `${occupancy(s)} / ${s.max_players}`);
    slots.setAttribute("aria-label", `${occupancy(s)} of ${s.max_players} player slots`);
    row.append(monogram(s), element("strong", "", s.name), slots);
    return row;
  });
  if (!rows.length) rows.push(element("p", "feed-state", "No public servers online."));
  preview.replaceChildren(...rows);
}, () => {
  status.textContent = received ? "Last update" : "Offline";
  lamp.className = "lamp error";
  if (!received) preview.replaceChildren(element("p", "feed-state", "Directory unavailable. Retrying shortly."));
});
