"use strict";
const $ = (s) => document.querySelector(s);
const colors = ["#017359", "#6163ca", "#bd541d", "#017995", "#ac3e83"];
const metrics = {
  memory_used_mib: ["VRAM used", "MiB", 1],
  power_mw: ["Power draw", "W", 1000],
  gpu_percent: ["GPU utilization", "%", 1],
  temperature_c: ["Temperature", "°C", 1],
};
const reasons = {
  external: ["Protected", "External activity detected"],
  hot: ["Cooling", "Thermal protection active"],
  ready: ["Quiet", "No activity observed"],
  unknown: ["Unknown", "Incomplete or inconsistent readings"],
};
let metric = "power_mw";
let latest;
const number = (v, unit = "", divisor = 1, digits = 0) =>
  v == null ? "—" : (v / divisor).toFixed(digits) + unit;

function item(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}
function stats(container, entries) {
  for (const [label, value] of entries) {
    const group = document.createElement("div");
    group.append(item("dt", label), item("dd", value));
    container.append(group);
  }
}
function showDevices(sample) {
  const cards = [],
    activity = [];
  for (const [i, d] of sample.devices.entries()) {
    const card = $("#device").content.firstElementChild.cloneNode(true);
    const [state, detail] = reasons[d.health] || reasons.unknown;
    card.querySelector("small").textContent = "GPU " + d.index;
    card.querySelector(".tag").textContent = state;
    card.querySelector("h2").textContent = d.model.replace(
      /^NVIDIA GeForce /,
      "",
    );
    stats(card.querySelector("dl"), [
      ["GPU use", number(d.gpu_percent, "%")],
      ["Power", number(d.power_mw, " W", 1000, 2)],
      ["Temp", number(d.temperature_c, " °C")],
      ["Fan 0", number(d.fan_percent, "%")],
    ]);
    card.querySelector(".memory span:last-child").textContent =
      number(d.memory_used_mib) + " / " + number(d.memory_total_mib) + " MiB";
    const meter = card.querySelector("meter");
    if (d.memory_total_mib && d.memory_used_mib != null) {
      meter.max = d.memory_total_mib;
      meter.value = d.memory_used_mib;
    } else meter.hidden = true;
    const panel = document.createElement("div");
    panel.className = "panel protection";
    const label = item("b", "GPU " + d.index);
    label.style.color = colors[i % colors.length];
    panel.append(label, item("strong", detail));
    const counts = item(
      "p",
      number(d.processes) +
        " unique processes · " +
        number(d.compute_processes) +
        " compute · " +
        number(d.graphics_processes) +
        " graphics",
    );
    const list = document.createElement("dl");
    stats(list, [
      ["Encoder", number(d.encoder_percent, "%")],
      ["Decoder", number(d.decoder_percent, "%")],
      ["Memory I/O", number(d.memory_percent, "%")],
      ["Limit", number(d.power_limit_mw, " W", 1000)],
    ]);
    panel.append(counts, list);
    cards.push(card);
    activity.push(panel);
  }
  $("#cards").replaceChildren(...cards);
  $("#activity").replaceChildren(...activity);
  $("#driver").textContent = "Driver " + sample.driver;
  $("#clock").textContent =
    new Date(sample.sampled_at_ms).toLocaleTimeString("en-GB") + " local";
}

function draw() {
  if (!latest || $("#content").hidden) return;
  const [title, unit, scale] = metrics[metric];
  $("#chart-heading").textContent = title;
  const canvas = $("canvas");
  const ctx = canvas.getContext("2d");
  const { width: w, height: h } = canvas.getBoundingClientRect();
  const factor = window.devicePixelRatio || 1;
  canvas.width = w * factor;
  canvas.height = h * factor;
  ctx.scale(factor, factor);
  const end = latest.sampled_at_ms;
  const start = end - 60000;
  const values = latest.devices.flatMap((d) =>
    d.history
      .filter((p) => p.at_ms >= start && p[metric] != null)
      .map((p) => p[metric] / scale),
  );
  const pad = metric === "power_mw" ? 0.4 : 2;
  const low =
    metric === "gpu_percent"
      ? 0
      : Math.max(0, Math.floor(Math.min(...values, Number.MAX_VALUE) - pad));
  const min = values.length ? low : 0;
  const max =
    metric === "gpu_percent" ? 100 : Math.ceil(Math.max(...values, 0) + pad);
  const left = metric === "memory_used_mib" ? 74 : 56;
  const x = (at) => left + ((w - left - 8) * (at - start)) / 60000;
  const y = (value) => 12 + ((h - 42) * (max - value)) / (max - min);
  ctx.font = "11px ui-monospace, monospace";
  ctx.fillStyle = "#586e68";
  for (let n = 0; n <= 4; n++) {
    const v = min + (n * (max - min)) / 4;
    ctx.fillText(
      Number(v.toFixed(metric === "memory_used_mib" ? 0 : 2)) + " " + unit,
      0,
      y(v) + 4,
    );
    ctx.strokeStyle = "#e4ede8";
    ctx.beginPath();
    ctx.moveTo(left, y(v));
    ctx.lineTo(w - 8, y(v));
    ctx.stroke();
    ctx.textAlign = n === 0 ? "left" : n === 4 ? "right" : "center";
    ctx.fillText(
      n === 4 ? "Now" : "−" + (60 - n * 15) + "s",
      x(start + n * 15000),
      h - 4,
    );
    ctx.textAlign = "left";
  }
  const legend = [];
  for (const [i, d] of latest.devices.entries()) {
    const color = colors[i % colors.length];
    const label = item(
      "b",
      "● GPU " +
        d.index +
        "   " +
        number(d[metric], " " + unit, scale, scale === 1 ? 0 : 2),
    );
    label.style.color = color;
    legend.push(label);
    ctx.strokeStyle = ctx.fillStyle = color;
    ctx.lineWidth = 2;
    ctx.beginPath();
    let last = null;
    for (const p of d.history) {
      if (p.at_ms < start || p[metric] == null) {
        last = null;
        continue;
      }
      const px = x(p.at_ms),
        py = y(p[metric] / scale);
      if (!last || p.at_ms - last > 2000) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
      last = p.at_ms;
    }
    ctx.stroke();
    if (d[metric] != null) {
      ctx.beginPath();
      ctx.arc(x(end), y(d[metric] / scale), 3.5, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  $("#legend").replaceChildren(...legend);
}
for (const button of document.querySelectorAll("[data-metric]")) {
  button.onclick = () => {
    $("[aria-pressed=true]").setAttribute("aria-pressed", false);
    button.setAttribute("aria-pressed", true);
    metric = button.dataset.metric;
    draw();
  };
}
addEventListener("resize", draw);

function showStatus(live) {
  $("#content").hidden = !live;
  $("#offline").hidden = live;
  $("#status").textContent = live ? "Live" : "Disconnected";
  $("#status").classList.toggle("connected", live);
  if (!live) $("#clock").textContent = "";
}
let lastChange = 0;
async function poll() {
  try {
    const response = await fetch("/api/v1/telemetry", {
      headers: { "X-GPUHarvest": "monitor" },
      cache: "no-store",
      signal: AbortSignal.timeout(2200),
    });
    if (!response.ok) throw Error("Telemetry unavailable");
    const sample = await response.json();
    if (!sample.devices.length) throw Error("No devices");
    if (sample.sampled_at_ms !== latest?.sampled_at_ms)
      lastChange = performance.now();
    if (performance.now() - lastChange >= 3000) throw Error("Stale sample");
    latest = sample;
    showStatus(true);
    showDevices(sample);
    showTrial(sample);
    draw();
  } catch {
    showStatus(false);
  } finally {
    setTimeout(poll, 1000);
  }
}
setInterval(() => {
  if (latest && performance.now() - lastChange >= 3000) showStatus(false);
}, 500);

const stageLabels = ["Background", "Paired", "Recovery"];
const phaseLabels = {
  preflight: "Checking devices",
  running: "Running",
  draining: "Releasing",
  complete: "Verified",
  interrupted: "Signal lost",
  stopped: "Stopped early",
  aborted: "Unconfirmed",
};
let energyMj = 0;
function updateCost() {
  const rate = $("#tariff");
  $("#cost").textContent =
    rate.validity.valid && Number.isFinite(rate.valueAsNumber)
      ? "≈ " + ((energyMj * rate.valueAsNumber) / 3.6e9).toFixed(8) + " THB"
      : "Enter a rate for cost";
}
$("#tariff").addEventListener("input", updateCost);

function stageCard(label, index, run) {
  const stage = run.stages[index];
  const active = index === run.stages.length && run.current;
  const jobs = stage?.assignments ?? active;
  const node = document.createElement("div");
  node.className = "stage";
  const state = stage ? "done" : active ? "active" : "idle";
  node.dataset.state = state;
  const heading = document.createElement("div");
  heading.className = "row";
  heading.append(
    item("b", label),
    item(
      "span",
      stage
        ? "✓ Verified"
        : active
          ? phaseLabels[run.phase]
          : ["stopped", "aborted", "interrupted"].includes(run.phase)
            ? "Unverified"
            : "Waiting",
    ),
  );
  node.append(heading);
  if (!jobs) return node;
  for (const job of [...jobs].sort((a, b) => a.gpu - b.gpu)) {
    const row = document.createElement("div");
    row.className = "assignment";
    const gpu = item("b", "GPU " + job.gpu);
    gpu.style.color = colors[job.gpu % colors.length];
    const name = job.kernel === "affine" ? "Affine" : "Transpose";
    const timing = stage?.mean_kernel_us[jobs.indexOf(job)];
    row.append(
      gpu,
      item("span", name),
      item("span", number(timing, " µs", 1, 1)),
    );
    node.append(row);
  }
  if (stage) {
    const [a, b] = stage.board_energy_mj;
    node.append(
      item("p", stage.drain_ms + " ms drain · " + number(a + b, " J", 1000, 2)),
    );
  }
  return node;
}

let lastTrial;
function showTrial(sample) {
  const view = sample.trial;
  const run = view?.last;
  const key = JSON.stringify([view, sample.trial_unavailable]);
  if (key === lastTrial) return;
  lastTrial = key;
  $("#trial").hidden = !view && !sample.trial_unavailable;
  const state = $("#trial-state");
  const phase = run?.phase;
  const stopped = phase === "aborted" || phase === "interrupted";
  const live = ["preflight", "running", "draining"].includes(phase);
  state.dataset.warn = Boolean(
    stopped || view?.paused || sample.trial_unavailable,
  );
  state.textContent = sample.trial_unavailable
    ? "Unavailable"
    : view?.paused
      ? live
        ? "Pause requested"
        : "Paused"
      : (phaseLabels[phase] ?? "Idle");
  const date = run && new Date(run.started_ms).toLocaleString("en-GB");
  $("#trial-info").textContent = sample.trial_unavailable
    ? "Cannot read the local diagnostic report."
    : !run
      ? "No recorded runs. Execution requires local CLI approval."
      : (live ? "Started " : "Last trial · ") +
        date +
        " local" +
        (stopped
          ? " · Release unconfirmed. Check the host before retrying."
          : phase === "complete" || phase === "stopped"
            ? " · Both GPUs released"
            : "");
  $("#stages").replaceChildren(
    ...(run ? stageLabels.map((s, i) => stageCard(s, i, run)) : []),
  );
  $("#estimate").hidden = !run?.stages.length;
  if (!run?.stages.length) return;
  const sum = (key) =>
    run.stages.flatMap((s) => s[key]).reduce((a, b) => a + b, 0);
  energyMj = sum("board_energy_mj");
  $("#totals").textContent =
    sum("verified_batches") +
    " verified batches · " +
    number(energyMj, " J", 1000, 2);
  updateCost();
}

poll();
