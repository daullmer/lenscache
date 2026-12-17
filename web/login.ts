"use strict";

const form = document.getElementById("login-form");
const password = document.getElementById("password");
const message = document.getElementById("login-message");
form.addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = form.querySelector("button");
  button.disabled = true;
  message.textContent = "";
  try {
    const response = await fetch("/api/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ password: password.value }),
    });
    if (!response.ok) throw new Error(await response.text());
    window.location.assign("/");
  } catch (error) {
    message.textContent = error.message || "Sign in failed.";
    password.value = "";
    button.disabled = false;
  }
});
