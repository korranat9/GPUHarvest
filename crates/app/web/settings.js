"use strict";
const $ = (id) => document.getElementById(id);
const endpoint = "/api/v1/shadow/settings";
const headers = {
  "X-GPUHarvest": "shadow",
  "Content-Type": "application/json",
};
function element(tag, text = "") {
  const el = document.createElement(tag);
  el.textContent = text;
  return el;
}
function field(parent, id, label, type, value, max, step) {
  const box = element("label", label);
  const input = element("input");
  input.id = id;
  input.type = type;
  if (type === "checkbox") {
    input.checked = value;
    box.prepend(input);
  } else {
    input.required = true;
    input.value = value;
    if (type === "number") {
      input.min = 0;
      input.max = max;
      input.step = step;
    }
    box.append(input);
  }
  parent.append(box);
  return input;
}
const clock = (m) =>
  [Math.floor(m / 60), m % 60].map((n) => String(n).padStart(2, "0")).join(":");
function windowFields(id, w) {
  const root = $(id);
  field(
    root,
    id + "Enabled",
    id === "peak" ? "Enable peak pricing" : "Restrict operating hours",
    "checkbox",
    w.enabled,
  );
  const days = element("div");
  days.className = "days";
  const times = element("div");
  times.className = "fields";
  root.append(days, times);
  ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].forEach((label, i) =>
    field(days, id + i, label, "checkbox", w.days[i]),
  );
  field(times, id + "Start", "Start", "time", clock(w.start));
  field(times, id + "End", "End", "time", clock(w.end));
}
function interval(id) {
  const days = Array.from({ length: 7 }, (_, i) => $(id + i).checked);
  const enabled = $(id + "Enabled").checked;
  if (enabled && !days.some(Boolean))
    throw Error("Select at least one day for " + id + ".");
  return {
    enabled,
    days,
    start: $(id + "Start").valueAsNumber / 60000,
    end: $(id + "End").valueAsNumber / 60000,
  };
}
let ids = [];
async function init() {
  const res = await fetch(endpoint, { headers });
  if (!res.ok) throw Error();
  const s = await res.json();
  windowFields("schedule", s.schedule);
  windowFields("peak", s.peak);
  field(
    $("rates"),
    "flat",
    "Base (THB/kWh)",
    "number",
    s.flat / 1000,
    1000,
    0.001,
  );
  field(
    $("rates"),
    "peakPrice",
    "Peak (THB/kWh)",
    "number",
    s.peak_price / 1000,
    1000,
    0.001,
  );
  const seen = new Set(Object.keys(s.devices));
  let live = false;
  try {
    const status = await (await fetch("/api/v1/shadow", { headers })).json();
    for (const row of status.view.rows) seen.add(String(row.index));
    live = true;
  } catch {}
  if (!live)
    $("devicesForm").append(
      element(
        "p",
        "Monitor unavailable. Only saved devices are shown. Reload after recovery.",
      ),
    );
  ids = [...seen].sort((a, b) => a - b);
  for (const id of ids) {
    const rule = s.devices[id] ?? {
      enabled: true,
      max_w: 0,
      minimum_net: 0,
      off_peak_only: false,
    };
    const box = element("fieldset");
    box.append(element("legend", "GPU " + id));
    const fields = element("div");
    fields.className = "fields";
    field(fields, "gpu" + id, "Enabled", "checkbox", rule.enabled);
    field(fields, "off" + id, "Off-peak only", "checkbox", rule.off_peak_only);
    field(fields, "watts" + id, "Maximum watts", "number", rule.max_w, 3000, 1);
    field(
      fields,
      "net" + id,
      "Minimum net (THB/day)",
      "number",
      rule.minimum_net / 1000,
      1000000,
      0.001,
    );
    box.append(fields);
    $("devicesForm").append(box);
  }
  $("save").disabled = false;
  $("feedback").textContent = "Changes affect simulated work only.";
}
const milli = (id) => Math.round($(id).valueAsNumber * 1000);
$("rules").onsubmit = async (e) => {
  e.preventDefault();
  if ($("save").disabled) return;
  $("save").disabled = true;
  try {
    const devices = {};
    for (const id of ids)
      devices[id] = {
        enabled: $("gpu" + id).checked,
        off_peak_only: $("off" + id).checked,
        max_w: $("watts" + id).valueAsNumber,
        minimum_net: milli("net" + id),
      };
    const payload = {
      flat: milli("flat"),
      peak_price: milli("peakPrice"),
      schedule: interval("schedule"),
      peak: interval("peak"),
      devices,
    };
    const res = await fetch(endpoint, {
      method: "POST",
      headers,
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(5000),
    });
    if (!res.ok) throw Error("Settings rejected. Check the values and retry.");
    $("feedback").textContent = "Saved. Applies on the next observation.";
  } catch (err) {
    $("feedback").textContent = err.message;
  } finally {
    $("save").disabled = false;
  }
};
init().catch(() => {
  $("feedback").textContent = "Settings unavailable. Reload to retry.";
});
