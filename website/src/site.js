const $ = (selector) => document.querySelector(selector);
const dialog = $("dialog"),
  query = $("dialog input"),
  results = $("#matches");
let index;
function matches() {
  const term = query.value.trim().toLowerCase();
  const items = index.filter(({ title, name }) => (title + " " + name).toLowerCase().includes(term));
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
    index ??= await (await fetch("/search.json")).json();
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
  const visible = $("nav").classList.toggle("open");
  $("#menu").setAttribute("aria-expanded", String(visible));
};
const side = $(".side");
if (side) {
  const screen = matchMedia("(max-width:800px)");
  const sync = () => {
    side.open = !screen.matches;
  };
  screen.onchange = sync;
  sync();
}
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
