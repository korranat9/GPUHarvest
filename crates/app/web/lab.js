"use strict";
const $ = (s) => document.querySelector(s);
const explanation = {
  paused: "Background work is paused.",
  protected: "Workload or thermal protection takes priority.",
  stale_quote: "The quote is at least 10 minutes old.",
  non_positive: "No profile covers its costs.",
  minimum_dwell: "Keep the current profile during the 10-minute wait.",
  small_gain: "The gain is too small to justify a change.",
  best_margin: "Highest positive margin after all modeled costs.",
};
let fixture,
  version = 0;
const money = (value) => (value / 1000).toFixed(3);
function element(type, text) {
  const node = document.createElement(type);
  node.textContent = text;
  return node;
}
async function compare() {
  const request = ++version;
  const root = $("#decisions");
  if (!$("form").checkValidity()) {
    root.textContent =
      "Enter a tariff from 0 to 1,000 with up to three decimal places.";
    return;
  }
  try {
    const scenario = structuredClone(fixture);
    scenario.tariff_milli_thb_kwh = Math.round($("#rate").valueAsNumber * 1000);
    const condition = $("#condition").value;
    if (condition === "external") scenario.devices[0].health = "external";
    if (condition === "hot") scenario.devices[1].health = "hot";
    if (condition === "stale") scenario.quote_age_s = 600;
    if (condition === "paused") scenario.paused = true;
    for (const device of scenario.devices) {
      if (condition === "dwell") device.dwell_s = 30;
      for (const p of device.profiles)
        p.gross_milli_thb_day = Math.round(
          (p.gross_milli_thb_day * Number($("#multiplier").value)) / 100,
        );
    }
    const response = await fetch("/api/v1/simulation/mining", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(scenario),
    });
    if (!response.ok) throw Error("Unavailable");
    const decisions = await response.json();
    if (request !== version) return;
    root.replaceChildren();
    for (const d of decisions) {
      const panel = document.createElement("div");
      panel.className = "panel result";
      panel.append(
        element("small", d.device + " / simulated choice"),
        element("h2", d.selected ?? "Idle"),
        element("p", explanation[d.outcome]),
      );
      for (const e of d.estimates) {
        const section = document.createElement("section");
        const details = document.createElement("dl");
        const profile = scenario.devices
          .find((g) => g.id === d.device)
          .profiles.find((p) => p.name === e.name);
        const title = document.createElement("div");
        title.className = "row";
        title.append(
          element("strong", e.name + " · " + profile.incremental_w + " W"),
          element("b", money(e.net_milli_thb) + " net"),
        );
        for (const [label, value] of [
          ["Gross", profile.gross_milli_thb_day],
          ["Fees", e.fees_milli_thb],
          ["Energy", e.energy_milli_thb],
          ["Switch", e.transition_milli_thb],
        ]) {
          const group = document.createElement("div");
          group.append(element("dt", label), element("dd", money(value)));
          details.append(group);
        }
        section.append(title, details);
        panel.append(section);
      }
      root.append(panel);
    }
  } catch {
    if (request === version)
      root.textContent = "Comparison unavailable. Try again.";
  }
}
async function start() {
  fixture = await (await fetch("/api/v1/simulation/mining")).json();
  $("form").onsubmit = (e) => e.preventDefault();
  $("form").oninput = compare;
  $("#reset").onclick = () => {
    $("form").reset();
    compare();
  };
  await compare();
}
start().catch(
  () => ($("#decisions").textContent = "Fixture unavailable. Reload to retry."),
);
