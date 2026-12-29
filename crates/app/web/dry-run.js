"use strict";
const $ = (s) => document.querySelector(s);
const url = "/api/v1/simulation/dry-run";
const key = "gpuharvest-dry-run-v1";
const reasons = {
  BestMargin: "Positive 24-hour estimate after fees and energy.",
  MinimumDwell: "Keep the current profile during the 10-minute wait.",
  SmallGain: "The gain is too small to justify switching.",
  Reserved: "Waiting for the rest of the requested group.",
  Reclaim: "An owner needs this GPU. Confirm the job stopped.",
  Protected: "Reserved for the owner or blocked by device health.",
  UnsafeDevice: "Device observation requires a stop.",
  StaleQuote: "Quote expired. Refresh it to recheck profitability.",
  NonPositive: "No profile covers its costs.",
  Expired: "The lease expired. Confirm the workload stopped.",
  Switch: "A better profile qualifies. Confirm the previous job stopped.",
  Restart: "Restart invalidated this grant. Confirm the stop.",
  Paused: "Background work is paused.",
  ReleaseRequested: "Waiting for confirmation of the stop.",
};
const pad = (n) => String(n).padStart(2, "0");
const clock = (s) =>
  [Math.floor(s / 3600), Math.floor(s / 60) % 60, s % 60].map(pad).join(":");
const money = (v) => (v / 1e6).toFixed(4);
const initial = [
  { op: "advance", seconds: 300 },
  { op: "advance", seconds: 60 },
];
let actions = [],
  paused = false,
  busy = false;
function el(tag, text, cls) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (cls) node.className = cls;
  return node;
}
function cardView(c, account) {
  const node = el("article");
  node.dataset.state = c.state;
  const top = el("div", null, "row");
  top.append(el("small", c.id), el("span", c.state, "tag"));
  const reason = c.wait_s
    ? "Eligible after " + clock(c.wait_s) + " of clear time."
    : (reasons[c.reason] ?? c.reason);
  const controls = el("div", null, "row");
  const observe = el("label", "Health");
  const picker = el("select");
  picker.setAttribute("aria-label", c.id + " health");
  for (const state of ["ready", "external", "hot", "unknown", "stale"]) {
    picker.add(new Option(state[0].toUpperCase() + state.slice(1), state));
  }
  picker.value = c.health;
  picker.onchange = () =>
    append({ op: "observe", gpu: c.id, health: picker.value });
  observe.append(picker);
  controls.append(
    observe,
    el(
      "span",
      (account.energy_ws / 3600).toFixed(2) +
        " Wh · " +
        money(account.net_micro_thb) +
        " THB",
      "usage",
    ),
  );
  node.append(top, el("h2", c.work ?? "Idle"), el("p", reason), controls);
  return node;
}
function leaseView(lease) {
  const { id, profile, gpus } = lease.request;
  const row = el("div", null, "lease");
  const labels = el("div");
  labels.append(
    el("b", profile + " · " + lease.status),
    el("span", id + " / " + gpus.join(" + ")),
  );
  row.append(labels);
  if (profile === "background" && lease.status === "granted") return row;
  const verify = lease.status === "draining" || lease.status === "verifying";
  const button = el(
    "button",
    verify ? "Confirm stop" : lease.status === "pending" ? "Cancel" : "Release",
    verify ? "primary" : "",
  );
  button.setAttribute("aria-label", button.textContent + " " + id);
  button.onclick = () =>
    append({
      op: verify ? "verify" : "release",
      id,
      generation: lease.generation,
    });
  row.append(button);
  return row;
}
function render(report) {
  const { snapshot, history, ledger } = report;
  paused = snapshot.paused;
  $("#pause").textContent = paused ? "Resume background" : "Pause background";
  $("#clock").textContent = clock(snapshot.now_s);
  $("#age").textContent =
    report.quote_age_s >= 600 ? "Expired" : "Age " + clock(report.quote_age_s);
  $("#price").value = (report.tariff_milli_thb_kwh / 1000).toFixed(3);
  $("#revenue").value = report.revenue_percent;
  $("#target").value = report.target ?? "";
  $("#devices-run").replaceChildren(
    ...history.at(-1).cards.map((c) => cardView(c, ledger[c.id])),
  );
  const leases = Object.values(snapshot.leases).filter(
    (l) => l.status !== "released",
  );
  $("#leases-run").replaceChildren(...leases.map(leaseView));
  if (!leases.length)
    $("#leases-run").append(
      el("p", "No outstanding leases. Advance time or request a device."),
    );
  const entries = [
    ["Gross", "gross"],
    ["Fees", "fees"],
    ["Energy", "energy"],
    ["Starts", "startup"],
    ["Net", "net"],
  ];
  const sum = (field) =>
    Object.values(ledger).reduce((total, row) => total + row[field], 0);
  const numbers = entries.map(([title, field]) => [
    title,
    money(sum(field + "_micro_thb")),
  ]);
  numbers.push(["Usage", (sum("energy_ws") / 3600).toFixed(2) + " Wh"]);
  $("#ledger").replaceChildren(
    ...numbers.map(([title, value]) => {
      const group = el("div");
      group.append(el("dt", title), el("dd", value));
      return group;
    }),
  );
  $("#count").textContent = actions.length + " / 64 actions";
  const lines = history
    .slice()
    .reverse()
    .map((f) => {
      const line = el("div", null, "record");
      line.append(el("time", clock(f.at_s)), el("b", f.action));
      for (const c of f.cards)
        line.append(
          el("span", c.id + " · " + (c.work ? c.work + " / " : "") + c.state),
        );
      return line;
    });
  $("#history").replaceChildren(...lines);
  $("#history").scrollTop = 0;
}
async function load(next) {
  if (busy) return;
  busy = true;
  $("main").inert = true;
  $("#error").textContent = "";
  try {
    const body = JSON.stringify({ actions: next });
    const response = await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body,
      signal: AbortSignal.timeout(6500),
    });
    if (!response.ok) {
      const details = await response.json().catch(() => null);
      throw Error(details?.error ?? "Could not replay these actions.");
    }
    const report = await response.json();
    actions = next;
    render(report);
    try {
      sessionStorage.setItem(key, body);
    } catch {
      $("#error").textContent =
        "Tab storage unavailable. Export to keep your actions.";
    }
  } catch (error) {
    $("#error").textContent =
      error.message + " Undo a step or reset to start again.";
  } finally {
    busy = false;
    $("main").inert = false;
    $("#undo").disabled = !actions.length;
  }
}
const append = (action) => load([...actions, action]);
$("#minute").onclick = () => append({ op: "advance", seconds: 60 });
$("#five").onclick = () => append({ op: "advance", seconds: 300 });
$("#pause").onclick = () => append({ op: "pause", paused: !paused });
$("#restart").onclick = () => append({ op: "restart" });
$("#reserve").onclick = () => {
  const profile = $("#task").value;
  const gpus = {
    inference: ["sim-0", "sim-1"],
    game: ["sim-0"],
    media: ["sim-1"],
  }[profile];
  append({ op: "reserve", profile, gpus });
};
$("#tariff").onsubmit = (e) => {
  e.preventDefault();
  append({
    op: "tariff",
    milli_thb_kwh: Math.round($("#price").valueAsNumber * 1000),
  });
};
$("#quote").onsubmit = (e) => {
  e.preventDefault();
  append({
    op: "quote",
    target: $("#target").value || null,
    revenue_percent: Number($("#revenue").value),
  });
};
$("#undo").onclick = () => load(actions.slice(0, -1));
$("#reset").onclick = () => load([]);
$("#example").onclick = async () => {
  try {
    const result = await (await fetch(url)).json();
    await load(result.actions);
  } catch {
    $("#error").textContent = "Could not load the example.";
  }
};
$("#export").onclick = () => {
  const file = new Blob([JSON.stringify({ actions }, null, 2)], {
    type: "application/json",
  });
  const link = document.createElement("a");
  link.href = URL.createObjectURL(file);
  link.download = "gpuharvest-dry-run.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
};
let saved;
try {
  saved = JSON.parse(sessionStorage.getItem(key));
} catch {
  saved = null;
}
load(Array.isArray(saved?.actions) ? saved.actions : initial);
