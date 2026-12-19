const $ = (selector) => document.querySelector(selector);
const dialog = $("dialog"),
  query = $("dialog input"),
  results = $("#matches");
let index;
let request = 0;
async function matches() {
  const current = ++request;
  const term = query.value.trim().toLowerCase();
  if (!term) {
    results.textContent = "输入关键词搜索文档";
    return;
  }
  const hits = await index.search(term);
  const pages = await Promise.all(hits.results.slice(0, 8).map(hit => hit.data()));
  if (current !== request) return;
  const items = pages.flatMap(page => page.sub_results.map(section => ({
    title: page.meta.title,
    name: section.title,
    href: section.url,
  }))).sort((a, b) => Number(b.name === term) - Number(a.name === term));
  results.replaceChildren(
    ...items.map(({ title, name, href }) => {
      const a = document.createElement("a"),
        section = document.createElement("small");
      section.textContent = title;
      a.href = href;
      a.append(section, name);
      a.onclick = () => dialog.close();
      return a;
    }),
  );
  if (!items.length) results.textContent = "没有匹配的章节，请换个关键词。";
  results.scrollTop = 0;
}
async function search() {
  dialog.showModal();
  query.select();
  try {
    index ??= await import(/* @vite-ignore */ "/pagefind/pagefind.js");
    matches();
  } catch {
    results.textContent = "文档索引加载失败，请重新打开搜索。";
  }
}
$("#search").onclick = search;
if (!navigator.platform.includes("Mac")) $("kbd").textContent = "Ctrl K";
query.oninput = () => {
  if (index) matches();
};
query.onkeydown = (e) => {
  if (e.key === "Enter" || e.key === "ArrowDown") {
    e.preventDefault();
    const a = results.querySelector("a");
    if (e.key === "Enter") a?.click();
    else a?.focus();
  }
};
document.addEventListener(
  "keydown",
  (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      search();
    }
    if (dialog.open && (e.ctrlKey || e.metaKey) && e.key === "Enter") e.stopImmediatePropagation();
  },
  true,
);
$("#menu").onclick = () => {
  const visible = $("nav").getAttribute("aria-expanded") !== "true";
  $("nav").setAttribute("aria-expanded", String(visible));
  $("#menu").setAttribute("aria-expanded", String(visible));
};
const tabs = document.querySelectorAll("[data-file]");
if (tabs.length) {
  const select = $("#sample");
  const refresh = () =>
    tabs.forEach((tab) => {
      tab.disabled = select.disabled;
      tab.setAttribute("aria-pressed", String(tab.dataset.file === select.value));
    });
  for (const tab of tabs)
    tab.onclick = () => {
      select.value = tab.dataset.file;
      select.dispatchEvent(new Event("change"));
      refresh();
      $("#source").focus({ preventScroll: true });
    };
  new MutationObserver(refresh).observe(select, { attributes: true, attributeFilter: ["disabled"] });
  refresh();
}
