// Runs in the head so the first painted frame uses this device's choice.
const appearance = (() => {
  const key = "unimatrix.appearance";
  const root = document.documentElement;
  const meta = document.querySelector('meta[name="theme-color"]');
  function apply(value) {
    const theme = value === "dark" ? "dark" : "light";
    root.dataset.theme = theme;
    root.style.colorScheme = theme;
    root.style.backgroundColor = meta.content = theme === "dark" ? "#0a111a" : "#f5f5f7";
  }
  let saved;
  try { saved = localStorage.getItem(key); } catch { /* Storage is optional. */ }
  apply(saved);
  return {
    get current() { return root.dataset.theme; },
    set(value) {
      apply(value);
      try { localStorage.setItem(key, root.dataset.theme); } catch { /* Keep this page's choice. */ }
    },
  };
})();
