"use strict";
const $ = (id) => document.getElementById(id);
const time = (ms) => new Date(ms).toLocaleTimeString("en-GB");
const labels = {
  external: "Reserved for existing work",
  hot: "Thermal hold",
  unknown: "Incomplete telemetry",
  stale: "Stale telemetry",
  non_positive: "No profitable job",
  minimum_dwell: "Minimum run time",
  small_gain: "Switch gain too small",
  best_margin: "Highest net return",
};
function line(tag, text, css = "") {
  const n = document.createElement(tag);
  n.textContent = text;
  n.className = css;
  return n;
}
function card({ health, decision: d }) {
  const el = document.createElement("article");
  const reason =
    labels[health] ||
    (d.estimates.length ? labels[d.outcome] : "No matching benchmark");
  el.append(
    line("small", "GPU " + d.device + " · " + health),
    line("h2", d.selected || (health === "ready" ? "Idle" : "Protected")),
    line("div", reason, "job"),
    line("div", "Estimated net · THB / day", "memory"),
  );
  for (const e of d.estimates) {
    const row = line("div", "", "row");
    row.append(
      line("span", e.name),
      line("strong", (e.net_milli_thb / 1000).toFixed(3)),
    );
    el.append(row);
  }
  return el;
}
function hold(reason) {
  $("summary").textContent = reason + " · All simulated assignments suspended";
  $("devices").replaceChildren();
  $("inputs").textContent = "Waiting for fresh telemetry, reports and prices.";
  $("time").textContent = "";
}
let expiry;
async function poll() {
  try {
    const res = await fetch("/api/v1/shadow", {
      headers: { "X-GPUHarvest": "shadow" },
      cache: "no-store",
      signal: AbortSignal.timeout(1500),
    });
    if (!res.ok) throw Error();
    const {
      view: v,
      error,
      changes,
      tariff_milli_thb_kwh: tariff,
      fee_bps: fee,
    } = await res.json();
    $("changes").replaceChildren(
      ...(changes.length
        ? changes.map((c) =>
            line(
              "p",
              time(c.at_ms) +
                " · GPU " +
                c.device +
                " · " +
                (c.from || "Idle") +
                " → " +
                (c.to || "Idle") +
                " · " +
                c.reason,
            ),
          )
        : [line("p", "No simulated starts, switches or releases yet.")]),
    );
    clearTimeout(expiry);
    if (!v) return hold(error);
    const remaining = v.valid_until_ms - Date.now();
    if (remaining <= 0) throw Error();
    expiry = setTimeout(() => hold("Expired observation"), remaining);
    $("summary").textContent =
      v.rows.filter((r) => r.decision.selected).length +
      " of " +
      v.rows.length +
      " GPUs assigned · Sample " +
      v.sequence +
      " at " +
      time(v.sampled_at_ms);
    $("devices").replaceChildren(...v.rows.map(card));
    $("inputs").textContent =
      (tariff / 1000).toFixed(3) +
      " THB/kWh · " +
      fee / 100 +
      "% fees · BTC bid " +
      (v.quote.btc_bid_satang / 100).toLocaleString("en-US") +
      " THB";
    $("time").textContent =
      "NiceHash " +
      time(v.quote.nicehash_date_s * 1000) +
      " · Bitkub " +
      time(v.quote.bitkub_date_s * 1000);
  } catch {
    hold("Connection unavailable");
  } finally {
    setTimeout(poll, 1000);
  }
}
poll();
