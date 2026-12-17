"use strict";

const button = document.getElementById("import");
const message = document.getElementById("message");
const latest = document.getElementById("latest");
const progress = document.getElementById("progress");
const history = document.getElementById("history");
const connection = document.getElementById("connection");

function render(jobs) {
  history.replaceChildren();
  const active = jobs.some((job) => job.status === "running");
  button.disabled = active;
  if (!jobs.length) {
    latest.textContent = "No imports yet.";
    history.textContent = "No imports yet.";
    progress.value = 0;
    return;
  }
  const job = jobs[0];
  latest.textContent = `${job.status} · ${job.completed} / ${job.total} files${job.current ? ` · ${job.current}` : ""}${job.error ? ` · ${job.error}` : ""}`;
  progress.max = Math.max(job.total, 1);
  progress.value = job.completed;
  for (const item of jobs) {
    const li = document.createElement("li");
    li.textContent = `#${item.id} · ${item.created} UTC · ${item.status} · ${item.completed}/${item.total}${item.error ? ` · ${item.error}` : ""}`;
    history.appendChild(li);
  }
}

button.addEventListener("click", async () => {
  button.disabled = true;
  message.textContent = "Starting import…";
  try {
    const response = await fetch("/api/import", { method: "POST" });
    if (!response.ok) throw new Error(await response.text());
    message.textContent = "Import started.";
  } catch (error) {
    message.textContent = `Could not start import: ${error.message}`;
    button.disabled = false;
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
events.onerror = () => { connection.textContent = "Reconnecting"; };
