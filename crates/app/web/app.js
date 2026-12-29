"use strict";
const $ = (s) => document.querySelector(s);
const steps = [
  [
    "Both devices are ready",
    "Each GPU has its own memory budget. The policy keeps 512 MiB in reserve on each card.",
  ],
  [
    "A background job takes GPU 0",
    "The scheduler checks memory on the requested device before it grants the lease.",
  ],
  [
    "Both devices are busy",
    "Each background job holds one GPU. Both jobs can yield when an owner request arrives.",
  ],
  [
    "Thirty seconds of background work",
    "The virtual clock moves forward. Both leases are still valid.",
  ],
  [
    "Inference needs both GPUs",
    "Both jobs must drain. The inference lease stays pending until both devices are free.",
  ],
  [
    "One GPU has cleared",
    "GPU 0 stays reserved for the group while GPU 1 finishes draining. No partial grant is possible.",
  ],
  [
    "Inference owns the pair",
    "Both releases are confirmed. The scheduler grants both GPUs to inference in a single step.",
  ],
  [
    "Inference is still protected",
    "Ninety seconds have passed. The lease remains valid on both GPUs.",
  ],
  [
    "Inference requests release",
    "The scheduler keeps both devices occupied until it receives a matching drain confirmation.",
  ],
  [
    "Both GPUs are available again",
    "The last confirmation matches generation 8. A new request can now use either device.",
  ],
];

let frames;
let index = 4;
let timer;

function render(i) {
  index = i;
  const frame = frames[i];
  const leases = Object.values(frame.leases);
  $("#step").textContent = "Step " + (i + 1) + " of " + steps.length;
  $("#title").textContent = steps[i][0];
  $("#detail").textContent = steps[i][1];
  $("#time").textContent = "Virtual clock  +" + frame.now_s + " s";
  $("#count").textContent = "Revision " + frame.revision;
  $("#prev").disabled = i === 0;
  $("#next").disabled = i === steps.length - 1;

  $("#devices").replaceChildren();
  for (const [id, device] of Object.entries(frame.devices)) {
    const job = leases.find(
      (l) =>
        ["draining", "granted", "verifying"].includes(l.status) &&
        l.request.gpus.includes(id),
    );
    const waiting = leases.some(
      (l) => l.status === "pending" && l.request.gpus.includes(id),
    );
    const used = job?.request.memory_mib ?? 0;
    const article = document.createElement("article");
    article.innerHTML =
      '<svg viewBox="0 0 172 90" aria-hidden="true"><use href="#card"/></svg><small></small><h2></h2><div class="job"></div><div class="memory"></div><meter aria-label="Reserved by workload"></meter>';
    article.querySelector("small").textContent =
      id + " / " + (job?.status ?? (waiting ? "reserved" : "ready"));
    article.querySelector("h2").textContent = device.model;
    article.querySelector(".job").textContent =
      job?.request.id ?? (waiting ? "Awaiting group" : "No active lease");
    article.querySelector(".memory").textContent =
      used / 1024 + " / " + device.memory_mib / 1024 + " GiB allocated";
    const meter = article.querySelector("meter");
    meter.max = device.memory_mib;
    meter.value = used;
    $("#devices").append(article);
  }

  const body = $("#leases");
  body.replaceChildren();
  if (!leases.length) {
    const cell = body.insertRow().insertCell();
    cell.colSpan = 5;
    cell.textContent = "No requests yet";
  }
  for (const l of leases) {
    const row = body.insertRow();
    for (const field of [l.request.id, l.request.gpus.join(", "), l.generation])
      row.insertCell().textContent = field;
    const state = document.createElement("span");
    state.className = l.status;
    state.textContent = l.status;
    row.insertCell().append(state);
    row.insertCell().textContent = l.reason.replaceAll("_", " ");
  }
  [...$("#timeline").children].forEach((button, j) => {
    button.classList.toggle("past", j < i);
    if (j === i) button.setAttribute("aria-current", "step");
    else button.removeAttribute("aria-current");
  });
  if (i === steps.length - 1) stopReplay();
}

function stopReplay() {
  clearInterval(timer);
  timer = null;
  $("#play").textContent = index === steps.length - 1 ? "Replay" : "Play";
}

function jump(i) {
  render(i);
  stopReplay();
}

async function start() {
  const response = await fetch("/api/v1/demo");
  frames = await response.json();
  if (frames.length !== steps.length) throw Error("Unexpected replay length");
  steps.forEach(([title], i) => {
    const button = document.createElement("button");
    button.title = title;
    button.setAttribute("aria-label", title);
    button.onclick = () => jump(i);
    $("#timeline").append(button);
  });
  $("#prev").onclick = () => jump(index - 1);
  $("#next").onclick = () => jump(index + 1);
  $("#play").onclick = () => {
    if (timer) return stopReplay();
    if (index === steps.length - 1) render(0);
    $("#play").textContent = "Pause";
    timer = setInterval(() => render(index + 1), 2800);
  };
  render(index);
}

$("#setup").onclick = () => {
  stopReplay();
  $("dialog").showModal();
};
$("form").oninput = () => ($("output").textContent = "");
$("form button").formNoValidate = true;
$("#validate").onclick = async () => {
  if (!$("form").reportValidity()) return;
  const policy = {
    reserve_mib: $("#reserve").valueAsNumber,
    max_ttl_s: $("#ttl").valueAsNumber,
  };
  try {
    const result = await fetch("/api/v1/onboarding/validate", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(policy),
    });
    $("output").textContent = result.ok
      ? "Valid draft. " +
        (16384 - policy.reserve_mib) +
        " MiB available per GPU."
      : "Could not validate this policy.";
  } catch {
    $("output").textContent = "Simulator unavailable. Check the local server.";
  }
};
start().catch(
  () => ($("#step").textContent = "Replay unavailable. Reload to try again."),
);
