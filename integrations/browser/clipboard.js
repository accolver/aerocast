// Chromium's extension worker has no DOM. Keep the selection in this
// short-lived extension document, never in a page controlled by a website.
chrome.runtime.onMessage.addListener((message, sender, respond) => {
  if (sender.id !== chrome.runtime.id || sender.tab || message?.target !== "clipboard" ||
      typeof message.text !== "string") return;
  const field = document.querySelector("textarea");
  field.value = message.text;
  field.select();
  try {
    respond(document.execCommand("copy"));
  } finally {
    field.value = "";
  }
});
