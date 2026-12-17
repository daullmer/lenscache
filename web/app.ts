"use strict";

const form = document.getElementById("import-form");
const folder = document.getElementById("folder");
const button = document.getElementById("import");
const message = document.getElementById("message");
const latest = document.getElementById("latest");
const progress = document.getElementById("progress");
const history = document.getElementById("history");
const connection = document.getElementById("connection");
const date = new Date();
folder.value = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}_Import`;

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
  button.disabled = true;
  message.textContent = "Starting import…";
  try {
    const response = await fetch("/api/import", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ folder: folder.value }),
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
