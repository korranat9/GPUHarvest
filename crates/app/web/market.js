"use strict";
const $ = (s) => document.querySelector(s);
const headers = {
  "X-GPUHarvest": "market",
  "Content-Type": "application/json",
};
const money = (n) => (n / 1000).toFixed(3);
const time = (s) => new Date(s * 1000).toLocaleTimeString("en-GB");
let reports,
  revision = 0,
  until = 0;
function node(tag, text) {
  const n = document.createElement(tag);
  n.textContent = text;
  return n;
}
function show(quote) {
  until = quote.expires_s * 1000;
  if (Date.now() >= until) throw Error("Expired quote");
  $("#notice").hidden = true;
  $("#quotes").hidden = false;
  $("#status").classList.add("connected");
  $("#status").textContent = "Live rates";
  const bid = quote.btc_bid_satang / 100;
  $("#bid").textContent =
    bid.toLocaleString("en-US", {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    }) + " THB";
  $("#dates").textContent =
    "NiceHash " +
    time(quote.nicehash_date_s) +
    " · Bitkub " +
    time(quote.bitkub_date_s) +
    "\nExpires " +
    time(quote.expires_s) +
    " local";
  $("#rates").replaceChildren(
    ...Object.entries(quote.femto_btc_per_gh_day).map(([name, amount]) => {
      const panel = node("div", "");
      panel.className = "panel";
      const btc = amount / 1e15;
      panel.append(
        node("small", name),
        node("strong", btc.toFixed(12)),
        node("span", "≈ " + (btc * bid).toFixed(3) + " THB"),
      );
      return panel;
    }),
  );
}
function offline(disabled) {
  until = 0;
  $("#status").textContent = disabled ? "Disabled" : "Unavailable";
  $("#status").classList.remove("connected");
  $("#notice").hidden = false;
  $("#notice").textContent = disabled
    ? "To use live quotes, restart the monitor or viewer with --market."
    : "Waiting for fresh responses from both providers. Estimates are unavailable.";
  $("#quotes").hidden = true;
  $("#message").textContent = "";
  $("#results").replaceChildren();
}
function result(row, report) {
  const d = report.devices.find((d) => d.device === row.device);
  const e = row.estimate;
  const section = node("section", "");
  const total = node("strong", money(e.net_milli_thb) + " THB net");
  total.className = "net" + (e.net_milli_thb < 0 ? " loss" : "");
  const list = node("dl", "");
  for (const [label, value] of [
    ["Gross", money(row.gross_milli_thb_day)],
    ["Fees", money(e.fees_milli_thb)],
    ["Energy", money(e.energy_milli_thb)],
    ["Power", d.mean_w + " W"],
  ]) {
    const cell = node("div", "");
    cell.append(node("dt", label), node("dd", value));
    list.append(cell);
  }
  section.append(
    node(
      "h3",
      "GPU " +
        row.device +
        " · " +
        row.algorithm +
        " · " +
        (d.mean_hs / 1e6).toFixed(2) +
        " MH/s",
    ),
    node(
      "p",
      (report.source === "fixture"
        ? "Simulated sample"
        : report.source === "rigel_api"
          ? "Rigel API"
          : "Offline lolMiner") +
        " · " +
        report.version +
        " · " +
        report.duration_s +
        " s · " +
        d.peak_c +
        " °C max",
    ),
    total,
    list,
    node(
      "p",
      "Break-even electricity rate ≈ " +
        (
          (row.gross_milli_thb_day - e.fees_milli_thb) /
          (24 * d.mean_w)
        ).toFixed(3) +
        " THB/kWh",
    ),
  );
  return section;
}
async function update() {
  const id = ++revision;
  const project = reports && $("form").checkValidity();
  const options = {
    headers,
    cache: "no-store",
    signal: AbortSignal.timeout(4500),
  };
  if (project) {
    options.method = "POST";
    options.body = JSON.stringify({
      benchmarks: reports,
      tariff_milli_thb_kwh: Math.round($("#tariff").valueAsNumber * 1000),
      fee_bps: Math.round($("#fee").valueAsNumber * 100),
    });
  }
  try {
    const res = await fetch("/api/v1/market", options);
    if (id !== revision) return;
    if (!res.ok) {
      if (res.status === 404 || res.status === 503)
        return offline(res.status === 404);
      $("#results").replaceChildren();
      const response = await fetch("/api/v1/market", {
        headers,
        cache: "no-store",
        signal: AbortSignal.timeout(4500),
      });
      const latest = await response.json();
      if (id !== revision) return;
      if (!response.ok) return offline(false);
      show(latest);
      $("#message").textContent =
        "Check the report format, measurement age, algorithm and fee inputs. Reports expire after 24 hours.";
      return;
    }
    const data = await res.json();
    if (id !== revision) return;
    show(project ? data.quote : data);
    $("#results").replaceChildren(
      ...(project
        ? data.estimates.flatMap((rows, i) =>
            rows.map((row) => result(row, reports[i])),
          )
        : []),
    );
    if (
      project &&
      data.estimates.flat().every((row) => row.estimate.net_milli_thb <= 0)
    ) {
      $("#message").textContent =
        "Idle is cheaper at these settings. Estimates use board power only. Adjust the example tariff and fees for your setup.";
      return;
    }
    $("#message").textContent = project
      ? "Estimates use board power only. Fees start at zero. Adjust the example tariff and fees for your setup."
      : reports
        ? "Enter a valid tariff and fee."
        : "";
  } catch {
    if (id === revision) offline(false);
  }
}
function choose(values) {
  reports = values;
  $("#results").replaceChildren();
  const sample = reports.some((r) => r.source === "fixture");
  $("#source").textContent =
    (sample ? "Includes simulated data" : "Benchmark reports") +
    " · " +
    reports.length +
    (reports.length === 1 ? " file · " : " files · ") +
    reports.reduce((n, r) => n + r.samples, 0) +
    " readings · " +
    new Date(
      Math.min(...reports.map((r) => r.measured_s)) * 1000,
    ).toLocaleString("en-GB") +
    " local";
  update();
}
let selection = 0;
$("#example").onclick = async () => {
  const id = ++selection;
  $("#report").value = "";
  try {
    const response = await fetch("/api/v1/market/example");
    const example = await response.json();
    if (id === selection) choose([example]);
  } catch {
    if (id === selection) offline(false);
  }
};
$("#report").onchange = async () => {
  const id = ++selection;
  ++revision;
  reports = null;
  $("#results").replaceChildren();
  $("#source").textContent = "";
  try {
    const files = [...$("#report").files];
    if (!files.length || files.length > 16 || files.some((f) => f.size > 65536))
      throw Error();
    const inputs = await Promise.all(
      files.map(async (f) => JSON.parse(await f.text())),
    );
    if (id !== selection) return;
    if (
      inputs.some(
        (d) =>
          !Array.isArray(d.devices) ||
          !["rigel_api", "fixture", "lolminer_offline"].includes(d.source),
      )
    )
      throw Error();
    if (new TextEncoder().encode(JSON.stringify(inputs)).length > 8000)
      throw Error();
    choose(inputs);
  } catch {
    $("#message").textContent =
      "Choose up to 16 normalized reports smaller than 8 KB combined.";
  }
};
async function init() {
  try {
    const res = await fetch("/api/v1/market/reports", { headers });
    const data = await res.json();
    if (data.length) {
      $("#recorded").hidden = false;
      $("#recorded").onclick = () => {
        ++selection;
        $("#report").value = "";
        choose(data);
      };
      if (!selection) choose(data);
      return;
    }
  } catch {}
  if (!selection) update();
}
$("form").onsubmit = (e) => e.preventDefault();
for (const field of ["#fee", "#tariff"])
  $(field).oninput = () => {
    $("#results").replaceChildren();
    update();
  };
setInterval(update, 15000);
setInterval(() => {
  if (until && Date.now() >= until) offline(false);
}, 1000);
init();
