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
  if (!live) {
    try {
      const saved = await (
        await fetch("/api/v1/shadow/reference-devices", { headers })
      ).json();
      for (const id of saved) seen.add(String(id));
    } catch {}
  }
  if (!live)
    $("devicesForm").append(
      element(
        "p",
        "Monitor unavailable. Showing saved policies and benchmark indices. Reload after recovery.",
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
  $("preview").disabled = false;
  compare();
  $("replay").disabled = false;
  if (location.hash === "#backtest") {
    $("backtest").scrollIntoView();
    replay();
  }
  if (location.hash === "#forecast") $("forecast").scrollIntoView();
  $("feedback").textContent = "Changes affect simulated work only.";
}
const milli = (id) => Math.round($(id).valueAsNumber * 1000);
$("rules").onsubmit = async (e) => {
  e.preventDefault();
  if ($("save").disabled) return;
  $("save").disabled = true;
  try {
    const payload = draft();
    invalidate();
    const res = await fetch(endpoint, {
      method: "POST",
      headers,
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(5000),
    });
    if (!res.ok) throw Error("Settings rejected. Check the values and retry.");
    compare();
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

function draft() {
  const devices = {};
  for (const id of ids)
    devices[id] = {
      enabled: $("gpu" + id).checked,
      off_peak_only: $("off" + id).checked,
      max_w: $("watts" + id).valueAsNumber,
      minimum_net: milli("net" + id),
    };
  return {
    flat: milli("flat"),
    peak_price: milli("peakPrice"),
    schedule: interval("schedule"),
    peak: interval("peak"),
    devices,
  };
}
let revision = 0;
function invalidate() {
  replayVersion++;
  $("output").replaceChildren();
  $("replayStatus").textContent = "Run again to compare updated settings.";
  $("replay").disabled = false;
  revision++;
  $("comparison").hidden = true;
  $("forecastStatus").textContent =
    "Draft changed. Compare again to update the forecast.";
  $("preview").disabled = false;
}
$("rules").addEventListener("input", invalidate);
$("jump").onclick = () => $("forecast").scrollIntoView();
$("preview").onclick = compare;
const money = (x) => x.toFixed(5);
function render({
  current,
  draft,
  start,
  quote_s,
  fee_bps,
  protected: blocked,
  assume_free,
}) {
  const time = (minute) =>
    new Date(start + minute * 60000).toLocaleString("en-GB", {
      timeZone: "Asia/Bangkok",
      day: "2-digit",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    });
  const diff = draft.total.net - current.total.net;
  $("delta").textContent =
    blocked &&
    !assume_free &&
    current.total.gpu_minutes === 0 &&
    draft.total.gpu_minutes === 0
      ? "No eligible work. Check availability and margins."
      : diff === 0
        ? "Equal projected net"
        : "Draft " +
          (diff > 0 ? "gains " : "loses ") +
          money(Math.abs(diff)) +
          " THB over 24 hours";
  $("figures").replaceChildren();
  for (const [label, key] of [
    ["24 hours", null],
    ["Revenue", "gross"],
    ["Fees", "fees"],
    ["Electricity", "energy"],
    ["Net THB", "net"],
    ["Energy (kWh)", "kwh"],
    ["GPU-hours", "gpu_minutes"],
  ]) {
    const row = element("div");
    row.append(element("span", label));
    for (const [title, data] of [
      ["Current", current],
      ["Draft", draft],
    ])
      row.append(
        element(
          "strong",
          key
            ? money(data.total[key] / (key === "gpu_minutes" ? 60 : 1))
            : title,
        ),
      );
    $("figures").append(row);
  }
  const max = Math.max(...current.hours, ...draft.hours, 1e-12);
  $("bars").replaceChildren();
  const range = (a, b) => time(a) + " – " + time(b);
  for (let i = 0; i < 24; i++) {
    const button = element("button");
    button.type = "button";
    const text =
      range(i * 60, i * 60 + 60) +
      " · Current " +
      money(current.hours[i]) +
      " · Draft " +
      money(draft.hours[i]) +
      " THB";
    button.setAttribute("aria-label", text);
    const show = () => {
      $("hour").textContent = text;
    };
    button.onclick = button.onfocus = button.onmouseenter = show;
    for (const data of [current, draft]) {
      const ns = "http://www.w3.org/2000/svg";
      const svg = document.createElementNS(ns, "svg");
      svg.setAttribute("viewBox", "0 0 10 100");
      svg.setAttribute("preserveAspectRatio", "none");
      const h = (100 * data.hours[i]) / max;
      const rect = document.createElementNS(ns, "rect");
      rect.setAttribute("width", 10);
      rect.setAttribute("height", h);
      rect.setAttribute("y", 100 - h);
      svg.append(rect);
      button.append(svg);
    }
    $("bars").append(button);
    if (i === 0) show();
  }
  $("strip").replaceChildren(
    ...draft.peaks.map(([a, b]) => {
      const rect = document.createElementNS(
        "http://www.w3.org/2000/svg",
        "rect",
      );
      rect.setAttribute("x", a);
      rect.setAttribute("width", b - a);
      rect.setAttribute("height", 8);
      return rect;
    }),
  );
  $("axis").replaceChildren(
    ...[0, 6, 12, 18, 24].map((h) => element("span", time(h * 60).slice(-5))),
  );
  $("windows").replaceChildren();
  for (const [label, data] of [
    ["Current", current],
    ["Draft", draft],
  ]) {
    const box = element("div");
    box.append(element("strong", label + " · Best times"));
    box.append(
      element(
        "div",
        data.best.length
          ? data.best.map(([a, b]) => range(a, b)).join(" / ") +
              " · " +
              money(data.best_hourly_thb) +
              " THB/hour"
          : "No profitable eligible window. Stay idle.",
      ),
    );
    $("windows").append(box);
  }
  $("windows").append(
    element(
      "p",
      draft.peaks.length
        ? "Draft peak · " + draft.peaks.map(([a, b]) => range(a, b)).join(" / ")
        : "No peak hours in draft.",
    ),
  );
  $("basis").textContent =
    range(0, 1440) +
    " ICT · Rates observed " +
    time((quote_s * 1000 - start) / 60000) +
    " · Fees " +
    fee_bps / 100 +
    "% · " +
    blocked +
    " protected now. " +
    (assume_free
      ? "Existing workloads assumed finished. Heat and missing data still block work."
      : "Availability held constant.") +
    " Unprofitable time earns zero. Select an hour for details.";
  $("comparison").hidden = false;
  $("forecastStatus").textContent =
    "Preview only. Save settings to apply the draft.";
}
async function compare() {
  if (!$("rules").reportValidity()) return;
  const version = ++revision;
  $("preview").disabled = true;
  $("comparison").hidden = true;
  $("forecastStatus").textContent = "Comparing policies…";
  try {
    const res = await fetch("/api/v1/shadow/forecast", {
      headers,
      method: "POST",
      body: JSON.stringify({ draft: draft(), assume_free: $("free").checked }),
      signal: AbortSignal.timeout(5000),
    });
    if (!res.ok)
      throw Error(
        "Forecast unavailable. Check settings, fresh quotes, telemetry and benchmark reports.",
      );
    const data = await res.json();
    if (version === revision) render(data);
  } catch (err) {
    if (version === revision) $("forecastStatus").textContent = err.message;
  } finally {
    if (version === revision) $("preview").disabled = false;
  }
}

let replayVersion = 0;
$("jumpBack").onclick = () => $("backtest").scrollIntoView();
$("replay").onclick = replay;
const ict = (ms) =>
  new Date(ms).toLocaleString("en-GB", {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    timeZone: "Asia/Bangkok",
  });
function resultCard(w) {
  const box = element("section");
  const percent = ((100 * w.covered) / (1440 * w.days)).toFixed(3);
  box.append(
    element("h3", w.days + " days"),
    element(
      "small",
      w.covered + " of " + 1440 * w.days + " min · " + percent + "%",
    ),
  );
  if (!w.covered) {
    box.append(element("p", "Waiting for complete price intervals."));
    return box;
  }
  const diff = w.draft.net - w.current.net;
  box.append(
    element(
      "p",
      diff === 0
        ? "Equal net"
        : (diff > 0 ? "Draft ahead by " : "Current ahead by ") +
            money(Math.abs(diff)) +
            " THB",
    ),
  );
  for (const [name, key] of [
    ["THB", null],
    ["Revenue", "gross"],
    ["Fees", "fees"],
    ["Electricity", "energy"],
    ["Net", "net"],
    ["kWh", "kwh"],
    ["GPU hours", "gpu_minutes"],
  ]) {
    const row = element("div");
    row.className = "compareRow";
    row.append(element("span", name));
    for (const [label, data] of [
      ["Current", w.current],
      ["Draft", w.draft],
    ])
      row.append(
        element(
          "strong",
          key ? money(data[key] / (key === "gpu_minutes" ? 60 : 1)) : label,
        ),
      );
    box.append(row);
  }
  const details = element("details");
  details.append(element("summary", "Net THB by 24-hour period"));
  for (const day of w.daily.slice().reverse()) {
    details.append(
      element(
        "p",
        "Through " +
          ict(day.end) +
          " · " +
          (day.minutes
            ? day.minutes +
              " min · Current " +
              money(day.current) +
              " / Draft " +
              money(day.draft)
            : "No coverage"),
      ),
    );
  }
  box.append(details);
  return box;
}
async function replay() {
  if (!$("rules").reportValidity()) return;
  const version = ++replayVersion;
  $("output").replaceChildren();
  $("replay").disabled = true;
  $("replayStatus").textContent = "Replaying recorded prices…";
  try {
    const res = await fetch("/api/v1/shadow/backtest", {
      method: "POST",
      headers,
      body: JSON.stringify(draft()),
      signal: AbortSignal.timeout(20000),
    });
    if (!res.ok)
      throw Error(
        "Backtest unavailable. Check benchmark reports and settings.",
      );
    const data = await res.json();
    if (version !== replayVersion) return;
    $("output").replaceChildren(...data.windows.map(resultCard));
    $("replayStatus").textContent =
      "Through " +
      ict(data.end) +
      " ICT · Benchmark reference " +
      ict(data.measured_s * 1000) +
      " · " +
      data.fee_bps / 100 +
      "% fees. Observed minutes only, with no extrapolation.";
    $("priceHistory").replaceChildren(
      ...data.prices.reverse().map((row) => {
        const box = element("div");
        box.append(
          element(
            "strong",
            new Date(row.date_ms).toISOString().slice(0, 10) +
              " · " +
              row.count +
              " samples",
          ),
        );
        box.append(
          element(
            "p",
            "BTC/THB · Low " +
              row.low / 100 +
              " · High " +
              row.high / 100 +
              " · Last " +
              row.last / 100,
          ),
        );
        box.append(
          element(
            "p",
            "Last BTC/GH/day · " +
              Object.entries(row.rates)
                .map(([k, v]) => k + " " + (v / 1e15).toFixed(12))
                .join(" · "),
          ),
        );
        return box;
      }),
    );
  } catch (err) {
    if (version === replayVersion) $("replayStatus").textContent = err.message;
  } finally {
    if (version === replayVersion) $("replay").disabled = false;
  }
}
