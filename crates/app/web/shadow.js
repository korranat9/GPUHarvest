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
function activityLines(a) {
  const count = a.processes;
  const clients =
    count == null
      ? "Client count unavailable"
      : count + (count === 1 ? " client" : " clients");
  const memory =
    a.memory_used_mib != null && a.memory_total_mib > 0
      ? a.memory_used_mib.toLocaleString("en-US") +
        " / " +
        a.memory_total_mib.toLocaleString("en-US") +
        " MiB"
      : "VRAM unavailable";
  const contexts = line(
    "div",
    clients +
      " · " +
      (a.compute_processes ?? "—") +
      " compute · " +
      (a.graphics_processes ?? "—") +
      " graphics",
    "job",
  );
  contexts.title =
    "A client can use both compute and graphics. Idle clients still reserve the GPU.";
  return [
    line("div", (a.gpu_percent ?? "—") + "% GPU · " + memory, "job"),
    contexts,
  ];
}
function card({
  activity = {},
  temperature_c,
  power_mw,
  efficiency,
  restriction,
  health,
  decision: d,
}) {
  const el = document.createElement("article");
  const reason =
    labels[health] ||
    restriction ||
    (d.estimates.length ? labels[d.outcome] : "No matching benchmark");
  el.append(
    line("small", "GPU " + d.device + " · " + health),
    line("h2", d.selected || (health === "ready" ? "Idle" : "Protected")),
    line("div", reason, "job"),
    line(
      "div",
      (temperature_c ?? "—") +
        " °C · " +
        (power_mw == null ? "—" : (power_mw / 1000).toFixed(1)) +
        " W live",
      "job",
    ),
    line(
      "div",
      "Fan target · " +
        (activity.fan_percent == null
          ? "Unavailable"
          : activity.fan_percent + "%"),
      "job",
    ),
    ...activityLines(activity),
    line("div", "Hold at 72 °C · Resume at ≤65 °C after 30 s", "job"),
    line("div", "Estimated net · THB / day", "memory"),
  );
  for (const e of d.estimates) {
    const row = line("div", "", "row");
    row.append(
      line("span", e.name),
      line("strong", (e.net_milli_thb / 1000).toFixed(3)),
    );
    el.append(row);
    if (efficiency[e.name] != null)
      el.append(
        line(
          "div",
          efficiency[e.name].toFixed(3) + " MH/s per W · benchmark",
          "job",
        ),
      );
  }
  return el;
}
function hold(reason) {
  resetPreview();
  tariffNow = null;
  pearl();
  warn(reason);
  $("summary").textContent = reason + " · All simulated assignments suspended";
  $("devices").replaceChildren();
  $("inputs").textContent = "Waiting for fresh telemetry, reports and prices.";
  $("time").textContent = "";
}
const stamp = (ms) => new Date(ms).toLocaleString("en-GB");
function metrics(t) {
  const box = line("div", "", "metrics");
  for (const [name, value] of [
    ["Revenue", t.gross_thb],
    ["Fees", t.fees_thb],
    ["Electricity", t.energy_thb],
    ["Net", t.net_thb],
  ]) {
    const item = line("div", "");
    item.append(
      line("small", name + " · THB"),
      line("strong", value.toFixed(6)),
    );
    box.append(item);
  }
  return box;
}
function runtime(t) {
  return (
    (t.gpu_ms / 3600000).toFixed(5) +
    " GPU-hours · " +
    t.kwh.toFixed(6) +
    " kWh"
  );
}
function renderLedger(data) {
  $("checkpoint").textContent =
    "Saved " +
    stamp(data.saved_ms) +
    (data.restored_ms
      ? " · Restored from " + stamp(data.restored_ms)
      : " · New ledger");
  $("totals").replaceChildren(metrics(data.total));
  $("runtime").textContent = runtime(data.total);
  const expanded = new Set(
    [...$("breakdown").querySelectorAll("details[open]")].map((d) => d.id),
  );
  $("breakdown").replaceChildren(
    ...Object.entries(data.devices).map(([id, t]) => {
      const detail = line("details", "");
      detail.id = "device-" + id;
      detail.open = expanded.has(detail.id);
      detail.append(
        line("summary", "GPU " + id + " · " + runtime(t)),
        metrics(t),
      );
      return detail;
    }),
  );
}
function renderChanges(changes) {
  $("changes").replaceChildren(
    ...(changes.length
      ? changes.map((c) =>
          line(
            "p",
            stamp(c.at_ms) +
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
}
let browsing = false,
  before;
$("archive").onclick = async () => {
  $("archive").disabled = true;
  $("latest").disabled = true;
  try {
    const res = await fetch(
      "/api/v1/shadow/history" + (before ? "?before=" + before : ""),
      {
        headers: { "X-GPUHarvest": "shadow" },
        signal: AbortSignal.timeout(3000),
      },
    );
    if (!res.ok) throw Error();
    const page = await res.json();
    if (page.length) {
      browsing = true;
      before = page.at(-1)[0];
      renderChanges(page.map((pair) => pair[1]));
      $("latest").hidden = false;
      $("archive").textContent = "Older";
    }
    $("archive").hidden = browsing && page.length < 32;
    $("page-status").textContent =
      page.length < 32 ? "End of history" : "Saved transitions";
  } catch {
    $("page-status").textContent = "History unavailable";
  } finally {
    $("archive").disabled = false;
    $("latest").disabled = false;
  }
};
$("latest").onclick = () => {
  browsing = false;
  before = undefined;
  $("archive").hidden = false;
  $("archive").textContent = "Browse history";
  $("latest").hidden = true;
  $("page-status").textContent = "";
  $("changes").replaceChildren();
};
let tariffNow = null;
function pearl() {
  const box = $("prlResult");
  if (tariffNow == null) {
    box.textContent = "Waiting for the active tariff.";
    return;
  }
  const fields = ["yieldPrl", "pricePrl", "powerPrl", "feePrl"].map($);
  if (!fields.every((f) => f.validity.valid)) {
    box.textContent =
      "Enter all four values to compare at " +
      tariffNow.toFixed(3) +
      " THB/kWh.";
    return;
  }
  const [yieldDaily, price, watts, fee] = fields.map((f) => f.valueAsNumber);
  const cost = ((watts * 24) / 1000) * tariffNow;
  const rate = price * (1 - fee / 100);
  const net = yieldDaily * rate - cost;
  const text =
    net.toFixed(5) +
    " THB net/day at flat rate · " +
    cost.toFixed(5) +
    " THB electricity · " +
    (rate > 0
      ? (cost / rate).toFixed(6) + " PRL/day to break even"
      : "No retained revenue");
  if (box.textContent !== text) box.textContent = text;
}
$("pearl").oninput = pearl;
$("pearl").onsubmit = (e) => e.preventDefault();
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
      paused,
      error,
      changes,
      peak,
      ledger,
      tariff_milli_thb_kwh: tariff,
      fee_bps: fee,
    } = await res.json();
    renderPause(paused);
    renderLedger(ledger);
    if (!browsing) renderChanges(changes);
    clearTimeout(expiry);
    if (!v) return hold(error);
    const remaining = v.valid_until_ms - Date.now();
    if (remaining <= 0) throw Error();
    expiry = setTimeout(() => hold("Expired observation"), remaining);
    warn(
      v.rows
        .filter((r) => ["hot", "unknown", "stale"].includes(r.health))
        .map((r) => "GPU " + r.index + " · " + labels[r.health])
        .join(" / "),
    );
    $("summary").textContent =
      v.rows.filter((r) => r.decision.selected).length +
      " of " +
      v.rows.length +
      " GPUs assigned · Sample " +
      v.sequence +
      " at " +
      time(v.sampled_at_ms);
    $("devices").replaceChildren(...v.rows.map(card));
    const list = $("prlGpu");
    const devices = v.rows.map((r) => String(r.index));
    const key = v.rows.map((r) => r.index + "-" + r.health).join(",");
    if (list.dataset.key !== key) {
      const old = list.value;
      list.replaceChildren(...devices.map((id) => new Option("GPU " + id, id)));
      if (devices.includes(old)) list.value = old;
      list.dataset.key = key;
      resetPreview();
    }
    tariffNow = tariff / 1000;
    pearl();
    $("inputs").textContent =
      (peak ? "Peak · " : "Base · ") +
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

let previous = "",
  notify = false;
function warn(message) {
  if (previous === message) return;
  previous = message;
  $("alerts").hidden = !message;
  $("alerts").textContent = message;
  if (notify && message) {
    try {
      new Notification("GPUHarvest · Simulation", {
        body: message,
        tag: "shadow",
      });
    } catch {
      $("permission").textContent =
        "Desktop delivery unavailable. In-page alerts remain active.";
    }
  }
}
$("notify").onclick = async () => {
  try {
    notify =
      !notify &&
      "Notification" in window &&
      (await Notification.requestPermission()) === "granted";
    $("notify").textContent = notify
      ? "Disable browser alerts"
      : "Enable browser alerts";
    $("permission").textContent = notify
      ? "Enabled while this page is open."
      : "In-page alerts only.";
  } catch {
    $("permission").textContent = "Browser notifications unavailable.";
  }
};
const headers = { "X-GPUHarvest": "shadow" };
let reports = { daily: {}, monthly: {} },
  period = "daily",
  limit = 7;
function entries() {
  return Object.entries(reports[period]).sort(([a], [b]) => a.localeCompare(b));
}
function renderReports() {
  const data = entries(),
    bars = data.slice(period === "daily" ? -14 : -12);
  $("caption").textContent = bars.length
    ? "Gross THB · Latest " +
      bars.length +
      " active periods · Current period may be partial"
    : "No recorded runtime yet. Reports start with the first simulated interval after upgrading.";
  $("chart").replaceChildren();
  const max = Math.max(0, ...bars.map(([, t]) => t.gross_thb));
  for (const [date, t] of bars) {
    const bar = line("div", "", "bar");
    const meter = document.createElement("meter");
    meter.max = max || 1;
    meter.value = t.gross_thb;
    meter.setAttribute("aria-label", date + " revenue in THB");
    bar.append(
      line("span", date),
      meter,
      line("strong", t.gross_thb.toFixed(6)),
    );
    $("chart").append(bar);
  }
  const open = new Set(
    [...$("periods").querySelectorAll("details[open]")].map((e) => e.id),
  );
  $("periods").replaceChildren(
    ...data
      .slice(-limit)
      .reverse()
      .map(([date, t]) => {
        const detail = line("details", "");
        detail.id = "report-" + date;
        detail.open = open.has(detail.id);
        detail.append(
          line("summary", date + " · Net " + t.net_thb.toFixed(6) + " THB"),
          metrics(t),
          line("p", runtime(t)),
        );
        return detail;
      }),
  );
  $("more").hidden = data.length <= limit;
  $("csv").disabled = !data.length;
}
for (const key of ["daily", "monthly"])
  $(key).onclick = () => {
    $(period).setAttribute("aria-pressed", "false");
    period = key;
    limit = 7;
    $(period).setAttribute("aria-pressed", "true");
    renderReports();
  };
$("more").onclick = () => {
  limit += 14;
  renderReports();
};
$("csv").onclick = () => {
  const keys = [
    "gross_thb",
    "fees_thb",
    "energy_thb",
    "net_thb",
    "kwh",
    "gpu_ms",
  ];
  const lines = [
    ["period_ict", ...keys],
    ...entries().map(([date, t]) => [date, ...keys.map((k) => t[k])]),
  ];
  const a = document.createElement("a");
  a.href = URL.createObjectURL(
    new Blob([lines.map((row) => row.join(",")).join("\r\n")], {
      type: "text/csv",
    }),
  );
  a.download = "gpuharvest-simulation-" + period + ".csv";
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
};
async function refreshReports() {
  try {
    const res = await fetch("/api/v1/shadow/reports", {
      headers,
      signal: AbortSignal.timeout(4000),
    });
    if (!res.ok) throw Error();
    reports = await res.json();
    renderReports();
    $("report-error").textContent = "";
  } catch {
    $("report-error").textContent =
      "Report refresh failed. Displayed totals may be outdated.";
  } finally {
    setTimeout(refreshReports, 10000);
  }
}
refreshReports();

let trialRevision = 0;
function resetPreview() {
  trialRevision++;
  $("prlTable").replaceChildren();
  $("prlStatus").textContent = "";
  $("prlRun").disabled = false;
}
$("pearl").addEventListener("input", resetPreview);
$("prlControls").addEventListener("change", resetPreview);
$("prlRun").onclick = async () => {
  expireQuote();
  if (!$("pearl").reportValidity()) return;
  resetPreview();
  const rev = trialRevision;
  const status = $("prlStatus");
  const gross = Math.floor(
    $("yieldPrl").valueAsNumber * $("pricePrl").valueAsNumber * 1000,
  );
  if (gross > 4294967295) {
    status.textContent = "Daily gross exceeds the supported range.";
    return;
  }
  if (!$("prlGpu").value || tariffNow === null) {
    status.textContent = "Waiting for fresh observations.";
    return;
  }
  const device = Number($("prlGpu").value);
  const payload = {
    device,
    gross_milli_thb_day: gross,
    watts: Math.ceil($("powerPrl").valueAsNumber),
    fee_bps: Math.round($("feePrl").valueAsNumber * 100),
    assume_free: $("prlFree").checked,
  };
  $("prlRun").disabled = true;
  status.textContent = "Comparing…";
  try {
    const res = await fetch("/api/v1/shadow/pearl", {
      method: "POST",
      headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(5000),
    });
    if (!res.ok) throw Error();
    const data = await res.json();
    if (rev !== trialRevision) return;
    const diff = data.combined.total.net - data.measured.total.net;
    const cards = [];
    for (const [key, title] of [
      ["measured", "Benchmark jobs"],
      ["pearl", "PRL only"],
      ["combined", "Automatic mix"],
    ]) {
      const result = data[key],
        t = result.total;
      const panel = line("div", "", "prlCard");
      panel.append(
        line("small", title),
        line("strong", t.net.toFixed(5) + " THB net"),
      );
      for (const [label, value] of [
        ["Revenue", t.gross],
        ["Fees", t.fees],
        ["Electricity", t.energy],
        ["kWh", t.kwh],
      ]) {
        const row = line("div", "", "row");
        row.append(line("span", label), line("span", value.toFixed(5)));
        panel.append(row);
      }
      const items = Object.entries(result.minutes_by_profile).map(
        ([name, m]) => name + " " + m + " min",
      );
      panel.append(line("p", items.join(" · ") || "Idle for 24 hours"));
      cards.push(panel);
    }
    $("prlTable").replaceChildren(...cards);
    const protectedCard =
      data.health !== "ready" &&
      !(data.health === "external" && data.assume_free);
    status.textContent =
      "GPU " +
      device +
      " · " +
      (protectedCard
        ? "Protected throughout"
        : (diff >= 0 ? "+" : "") +
          diff.toFixed(5) +
          " THB with PRL available") +
      " · " +
      (data.assume_free
        ? "Existing work assumed finished"
        : "Current availability") +
      " · Start " +
      stamp(data.start) +
      " local · Market snapshot " +
      stamp(data.quote_s * 1000);
  } catch {
    if (rev === trialRevision)
      status.textContent =
        "Comparison unavailable. Check fresh benchmark and price data.";
  } finally {
    if (rev === trialRevision) $("prlRun").disabled = false;
  }
};

let pausedState = false,
  pendingPause = null;
function renderPause(paused) {
  pausedState = paused;
  if (pendingPause !== null && pendingPause !== paused) return;
  pendingPause = null;
  $("pause").disabled = false;
  $("pause").textContent = paused ? "Resume simulation" : "Pause simulation";
  $("pauseStatus").textContent = paused
    ? "Paused across restarts · Monitoring continues"
    : "";
}
$("pause").onclick = async () => {
  pendingPause = !pausedState;
  $("pause").disabled = true;
  $("pauseStatus").textContent = "Saving…";
  try {
    const response = await fetch("/api/v1/shadow/pause", {
      method: "POST",
      headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify({ paused: pendingPause }),
      signal: AbortSignal.timeout(4000),
    });
    if (!response.ok) throw Error();
  } catch {
    pendingPause = null;
    $("pauseStatus").textContent = "Update unconfirmed. Waiting for status.";
  }
};
let expiryPrl = 0,
  quoteVersion = 0;
$("pricePrl").addEventListener("input", () => {
  quoteVersion++;
  expiryPrl = 0;
  $("quoteInfo").textContent = "Manual price";
});
function expireQuote() {
  if (expiryPrl && Date.now() >= expiryPrl) {
    $("pricePrl").value = "";
    expiryPrl = 0;
    $("quoteInfo").textContent =
      "Price expired. Fetch again or enter a manual price.";
    resetPreview();
    pearl();
  }
}
setInterval(expireQuote, 1000);
$("quotePrl").onclick = async () => {
  const version = ++quoteVersion;
  $("quotePrl").disabled = true;
  $("quoteInfo").textContent = "Fetching PEARL/THB…";
  try {
    const res = await fetch("/api/v1/shadow/pearl/price", {
      headers,
      signal: AbortSignal.timeout(8000),
    });
    if (!res.ok) throw Error();
    const q = await res.json();
    if (version !== quoteVersion) return;
    expiryPrl = (q.last_updated_at + 300) * 1000;
    $("pricePrl").value = q.thb;
    $("quoteInfo").textContent =
      "CoinGecko · PEARL/THB · " +
      stamp(q.last_updated_at * 1000) +
      " · Expires " +
      time(expiryPrl);
    resetPreview();
    pearl();
    expireQuote();
  } catch {
    if (version === quoteVersion) {
      if (expiryPrl) {
        $("pricePrl").value = "";
        expiryPrl = 0;
        resetPreview();
        pearl();
      }
      $("quoteInfo").textContent =
        "Quote unavailable. Enter a manual price or retry later.";
    }
  } finally {
    $("quotePrl").disabled = false;
  }
};

function comparePoolChecks(history) {
  const [current, ...prior] = history;
  const block = document.createElement("div");
  const selector = document.createElement("select");
  selector.setAttribute("aria-label", "Earlier pool observation");
  for (const r of prior) selector.add(new Option(stamp(r.updatedAt)));
  const summary = line("div", "");
  summary.setAttribute("aria-live", "polite");
  const render = () => {
    const from = prior[selector.selectedIndex];
    const change = (a, b) => {
      if (!Number.isSafeInteger(a) || !Number.isSafeInteger(b)) return "—";
      const n = a - b;
      return n > 0 ? "+" + n : String(n);
    };
    summary.replaceChildren();
    for (const [label, delta] of [
      ["Valid shares", change(current.sharesValid, from.sharesValid)],
      ["Stale shares", change(current.sharesStale, from.sharesStale)],
      ["Invalid shares", change(current.sharesInvalid, from.sharesInvalid)],
      ["Unpaid balance", change(current.stats.balance, from.stats.balance)],
      ["Reported paid amount", change(current.stats.paid, from.stats.paid)],
      ["Payment count", change(current.paymentsTotal, from.paymentsTotal)],
    ]) {
      const row = line("div", "", "row");
      row.append(line("span", label), line("strong", delta));
      summary.append(row);
    }
  };
  selector.onchange = render;
  render();
  const download = line("button", "Export pool checks");
  download.type = "button";
  download.onclick = () => {
    const csv = [
      "observed_utc,valid,stale,invalid,reward_24h_raw,balance_raw,immature_raw,paid_raw,payment_count",
      ...history.map((r) =>
        [
          new Date(r.updatedAt).toISOString(),
          r.sharesValid,
          r.sharesStale,
          r.sharesInvalid,
          r["24hreward"],
          r.stats.balance,
          r.stats.immature,
          r.stats.paid,
          r.paymentsTotal,
        ].join(","),
      ),
    ].join("\r\n");
    const url = URL.createObjectURL(new Blob([csv], { type: "text/csv" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = "pool-checks.csv";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  const controls = line("div", "", "fields");
  controls.append(selector, download);
  block.append(
    line("h3", "Change since earlier check"),
    controls,
    summary,
    line(
      "p",
      "Account-wide changes can include other workers and counter resets. A change in shares does not confirm payment.",
    ),
  );
  return block;
}

let poolExpiry;
$("poolCheck").onclick = async () => {
  clearTimeout(poolExpiry);
  const panel = $("poolData"),
    note = $("poolNote");
  panel.replaceChildren();
  $("poolCheck").disabled = true;
  note.textContent = "Checking pool records…";
  try {
    const res = await fetch("/api/v1/shadow/pool", {
      headers,
      signal: AbortSignal.timeout(9000),
    });
    if (res.status === 404) {
      note.textContent =
        "Set GPUHARVEST_POOL_ADDRESS_FILE before starting shadow to enable account checks.";
      return;
    }
    if (!res.ok) throw Error();
    const { account: a, history } = await res.json();
    const remaining = a.updatedAt + 300000 - Date.now();
    if (!(remaining > 0)) throw Error();
    note.textContent =
      "Pool snapshot · " +
      stamp(a.updatedAt) +
      " · Raw pool units. Missing values are shown as —.";
    for (const [label, value] of [
      [
        "Valid / stale / invalid shares",
        [a.sharesValid, a.sharesStale, a.sharesInvalid].join(" / "),
      ],
      [
        "Last share",
        a.stats.lastShare ? stamp(a.stats.lastShare * 1000) : null,
      ],
      ["Reward · 24 hours", a["24hreward"]],
      ...[7, 30].map((d) => [
        "Reward · " + d + " days",
        a.sumrewards.find((r) => r.seconds === d * 86400)?.reward,
      ]),
      ["Unpaid balance", a.stats.balance],
      ["Immature", a.stats.immature],
      ["Paid", a.stats.paid],
      ["Payment count", a.paymentsTotal],
    ]) {
      const row = line("div", "", "row");
      row.append(line("span", label), line("strong", value ?? "—"));
      panel.append(row);
    }
    const earlier = history.slice(1);
    if (earlier.length) {
      panel.append(comparePoolChecks(history));
      const details = document.createElement("details");
      details.append(
        line("summary", "Earlier pool checks · " + earlier.length),
      );
      for (const r of earlier) {
        details.append(
          line(
            "p",
            stamp(r.updatedAt) +
              " · " +
              r.sharesValid +
              " valid shares · 24h reward " +
              r["24hreward"] +
              " · " +
              r.paymentsTotal +
              " payments",
          ),
        );
      }
      panel.append(details);
    }
    poolExpiry = setTimeout(() => {
      panel.replaceChildren();
      note.textContent = "Snapshot expired. Check pool records again.";
    }, remaining);
  } catch {
    note.textContent =
      "No fresh pool record available. Check the address file and connection.";
  } finally {
    $("poolCheck").disabled = false;
  }
};
