"use strict";

const form = document.getElementById("import-form");
const folder = document.getElementById("folder");
const expertMode = document.getElementById("expert-mode");
const datedFields = document.getElementById("dated-fields");
const expertFields = document.getElementById("expert-fields");
const importDate = document.getElementById("import-date");
const importName = document.getElementById("import-name");
const preview = document.getElementById("folder-preview");
const button = document.getElementById("import");
const message = document.getElementById("message");
const latest = document.getElementById("latest");
const progress = document.getElementById("progress");
const history = document.getElementById("history");
const connection = document.getElementById("connection");
const readerStatus = document.getElementById("reader-status");
const sourcePreview = document.getElementById("source-preview");
const sourceCounts = document.getElementById("source-counts");
const heifOnly = document.getElementById("heif-only");
const date = new Date();
importDate.value = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;

function chosenFolder() {
  if (expertMode.checked) return folder.value;
  const name = importName.value.trim().replace(/\s+/g, "_");
  return importDate.value && name ? `${importDate.value}_${name}` : "";
}

function updateNaming() {
  const expert = expertMode.checked;
  datedFields.hidden = expert;
  expertFields.hidden = !expert;
  importDate.disabled = expert;
  importName.disabled = expert;
  folder.disabled = !expert;
  importName.setCustomValidity("");
  preview.textContent = chosenFolder() || (expert ? "Enter a folder name" : "Choose a date and enter a name");
}

for (const radio of form.querySelectorAll('input[name="naming-mode"]')) {
  radio.addEventListener("change", updateNaming);
}
for (const field of [importDate, importName, folder]) {
  field.addEventListener("input", updateNaming);
}
updateNaming();

let cardReady = true;
let cardKey = "manual";
let previewKey = "";
let importRunning = false;

function updateButton() {
  button.disabled = importRunning || !cardReady;
}

const mountLabels = {
  no_card: "No card inserted.",
  ambiguous: "The card has several partitions and was not mounted.",
  mounted: "Card mounted read-only and ready to import.",
  releasing: "Import finished. Unmounting the card…",
  released: "Import finished and the card is unmounted. You can remove it safely.",
  failed: "The card could not be mounted.",
  error: "The card status is unavailable.",
};

async function updateReader() {
  try {
    const response = await fetch("/api/reader");
    if (response.status === 401) return window.location.assign("/login");
    if (!response.ok) throw new Error(await response.text());
    const { reader: status, mount } = await response.json();
    if (mount) {
      cardReady = mount.phase === "mounted";
      cardKey = `${mount.phase}:${mount.diskseq}`;
      updateButton();
      const label = mountLabels[mount.phase] || "Unknown card status.";
      const detail = mount.message && !["mounted", "no_card"].includes(mount.phase) ? ` ${mount.message}` : "";
      readerStatus.textContent = `${label}${mount.phase === "released" ? "" : detail}`;
      return;
    }
    cardReady = true;
    updateButton();
    const labels = {
      not_configured: "Reader detection is not configured; card presence is unknown.",
      reader_absent: "Reader not visible; no card can be detected.",
      no_partition: "Reader visible, but no card partition detected.",
      partition_detected: "Card partition detected, but not automatically mounted.",
      ambiguous: "Multiple card partitions detected; none has been selected.",
    };
    readerStatus.textContent = labels[status] || "Unknown reader status.";
  } catch (error) {
    readerStatus.textContent = `Reader status unavailable: ${error.message}`;
  }
}

async function updateSourcePreview() {
  // Counting walks the whole card, so a mounted card is only rescanned when it changes.
  if (cardKey === previewKey && cardKey !== "manual") return;
  previewKey = cardKey;
  if (!cardReady) {
    sourcePreview.replaceChildren();
    sourceCounts.replaceChildren();
    const item = document.createElement("li");
    item.textContent = "No card is ready.";
    sourcePreview.appendChild(item);
    return;
  }
  try {
    const response = await fetch("/api/source-preview");
    if (response.status === 401) return window.location.assign("/login");
    if (!response.ok) throw new Error(await response.text());
    const result = await response.json();
    sourcePreview.replaceChildren();
    sourceCounts.replaceChildren();
    const { heif, raw, other } = result.counts;
    for (const text of [`${heif + raw + other} files`, `${heif} HIF`, `${raw} RAW`, `${other} other`]) {
      const badge = document.createElement("span");
      badge.textContent = text;
      sourceCounts.appendChild(badge);
    }
    const entries = result.files.length ? result.files : ["No files found in DCIM."];
    if (result.more) entries.push("More files available…");
    for (const entry of entries) {
      const item = document.createElement("li");
      item.textContent = entry;
      sourcePreview.appendChild(item);
    }
  } catch (error) {
    previewKey = "";
    sourceCounts.replaceChildren();
    sourcePreview.replaceChildren();
    const item = document.createElement("li");
    item.textContent = `Source unavailable: ${error.message}`;
    sourcePreview.appendChild(item);
  }
}

async function refreshCard() {
  await updateReader();
  await updateSourcePreview();
  setTimeout(refreshCard, 5000);
}
refreshCard();

function render(jobs) {
  history.replaceChildren();
  importRunning = jobs.some((job) => job.status === "running");
  updateButton();
  if (!jobs.length) {
    latest.textContent = "No imports yet.";
    const li = document.createElement("li");
    li.textContent = "No imports yet.";
    history.appendChild(li);
    progress.value = 0;
    return;
  }
  const job = jobs[0];
  const eta = remainingTime(job);
  latest.textContent = `${job.folder || "Import"} · ${job.status} · ${job.completed} / ${job.total} files${eta}${job.current ? ` · ${job.current}` : ""}${job.error ? ` · ${job.error}` : ""}`;
  progress.max = Math.max(job.total, 1);
  progress.value = job.completed;
  for (const item of jobs) {
    const li = document.createElement("li");
    const title = document.createElement("strong");
    title.textContent = item.folder || `Import ${item.id}`;
    const detail = document.createElement("span");
    detail.textContent = `${item.created} UTC · ${item.status} · ${item.completed}/${item.total}${item.error ? ` · ${item.error}` : ""}`;
    li.append(title, detail);
    history.appendChild(li);
  }
}

const copyEstimates = new Map();
function remainingTime(job) {
  if (job.status !== "running" || job.total <= 0) {
    copyEstimates.delete(job.id);
    return "";
  }
  let estimate = copyEstimates.get(job.id);
  if (!estimate || job.completed < estimate.completed) {
    estimate = { startedAt: performance.now(), completed: job.completed };
    copyEstimates.set(job.id, estimate);
  }
  const filesCopied = job.completed - estimate.completed;
  const filesRemaining = job.total - job.completed;
  if (filesRemaining <= 0) return "";
  if (filesCopied <= 0) return " · estimating time remaining…";
  const secondsPerFile = (performance.now() - estimate.startedAt) / 1000 / filesCopied;
  return ` · about ${formatDuration(secondsPerFile * filesRemaining)} remaining`;
}

function formatDuration(seconds) {
  if (seconds < 60) return "less than a minute";
  const minutes = Math.ceil(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const remainingMinutes = minutes % 60;
  return remainingMinutes ? `${hours} hr ${remainingMinutes} min` : `${hours} hr`;
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!expertMode.checked && !importName.value.trim()) {
    importName.setCustomValidity("Enter a name.");
    importName.reportValidity();
    return;
  }
  button.disabled = true;
  message.textContent = "Starting import…";
  try {
    const response = await fetch("/api/import", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ folder: chosenFolder(), heif_only: heifOnly.checked }),
    });
    if (response.status === 401) return window.location.assign("/login");
    if (!response.ok) throw new Error(await response.text());
    message.textContent = "Import started.";
  } catch (error) {
    message.textContent = `Could not start import: ${error.message}`;
    updateButton();
  }
});

document.getElementById("logout").addEventListener("click", async () => {
  try {
    const response = await fetch("/api/logout", { method: "POST" });
    if (!response.ok && response.status !== 401) throw new Error(await response.text());
    window.location.assign("/login");
  } catch (error) {
    message.textContent = `Could not sign out: ${error.message}`;
  }
});

const events = new EventSource("/api/events");
events.addEventListener("jobs", (event) => {
  connection.textContent = "Connected";
  render(JSON.parse(event.data));
});
events.addEventListener("failure", (event) => {
  connection.textContent = "Error";
  message.textContent = `Could not read history: ${event.data}`;
});
events.onerror = async () => {
  connection.textContent = "Reconnecting";
  try {
    const response = await fetch("/api/jobs");
    if (response.status === 401) window.location.assign("/login");
  } catch {
    message.textContent = "Connection lost. Retrying…";
  }
};
