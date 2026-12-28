const api = globalThis.browser ?? chrome;
for (const box of document.querySelectorAll("input")) {
  const permission = { permissions: [box.value] };
  const refresh = async () => { box.checked = await api.permissions.contains(permission); };
  refresh();
  box.onchange = async () => {
    try {
      if (box.checked) await api.permissions.request(permission);
      else await api.permissions.remove(permission);
    } finally {
      await refresh();
    }
  };
}
document.querySelector("button").onclick = () => api.runtime.sendMessage("connect");
