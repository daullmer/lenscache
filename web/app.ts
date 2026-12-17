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

async function updateReader() {
  try {
    const response = await fetch("/api/reader");
    if (response.status === 401) return window.location.assign("/login");
    if (!response.ok) throw new Error(await response.text());
    const status = await response.json();
    const labels = {
      not_configured: "Reader detection is not configured. The card must already be mounted.",
      reader_absent: "The configured reader is not currently visible.",
      no_partition: "Reader detected; no card partition found.",
      partition_detected: "Card partition detected. Automatic mounting is not available yet.",
      ambiguous: "Multiple partitions detected. Automatic mounting is not available.",
    };
    readerStatus.textContent = labels[status] || "Unknown reader status.";
  } catch (error) {
    readerStatus.textContent = `Reader status unavailable: ${error.message}`;
  }
}
updateReader();
setInterval(updateReader, 5000);

function render(jobs) {
  history.replaceChildren();
  button.disabled = jobs.some((job) => job.status === "running");
  if (!jobs.length) {
    latest.textContent = "No imports yet.";
    const li = document.createElement("li");
    li.textContent = "No imports yet.";
    history.appendChild(li);
    progress.value = 0;
    return;
  }
  const job = jobs[0];
  latest.textContent = `${job.folder || "Import"} · ${job.status} · ${job.completed} / ${job.total} files${job.current ? ` · ${job.current}` : ""}${job.error ? ` · ${job.error}` : ""}`;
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
      body: JSON.stringify({ folder: chosenFolder() }),
    });
    if (response.status === 401) return window.location.assign("/login");
    if (!response.ok) throw new Error(await response.text());
    message.textContent = "Import started.";
  } catch (error) {
    message.textContent = `Could not start import: ${error.message}`;
    button.disabled = false;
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
