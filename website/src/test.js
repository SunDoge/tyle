import assert from "node:assert/strict";
import { chromium } from "playwright";
import { serve } from "./server.js";
import { pages as guides } from "./guides.js";

const server = serve(0);
const executablePath =
  process.env.CHROME || Bun.which("google-chrome") || Bun.which("chromium") || undefined;
const browser = await chromium.launch({ executablePath });
try {
  const page = await browser.newPage({ baseURL: server.url.href });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("response", (r) => {
    if (r.status() >= 400) errors.push(r.status() + " " + r.url());
  });
  page.setDefaultTimeout(8000);
  const text = (id, value) =>
    page.waitForFunction(
      ([id, value]) => document.getElementById(id).textContent === value,
      [id, value],
    );
  await page.goto("/");
  await text("value", "45");
  assert.equal(await page.inputValue("#fuel"), "100000000");
  await page.fill("#source", "fn main()->i64{let mut sum=0; for i in 0..1000000 {sum=sum+i;} sum}");
  await page.fill("#fuel", "1000000");
  await page.click("#run");
  await text("status", "T001");
  await page.click("#fuel-reset");
  await page.click("#run");
  await text("value", "499999500000");
  await page.fill("#fuel", "12345678");
  await page.click('[data-file="types.tyl"]');
  await page.click("#run");
  await text("value", "true");
  await page.fill("#source", "fn main()->i64{40 + 2}");
  await page.keyboard.press("Control+Enter");
  await text("value", "42");
  await page.click("#reset");
  await page.click("#run");
  await text("value", "true");
  await page.keyboard.press("Control+k");
  await page.fill("dialog input", "容器操作");
  await page.locator("#matches a").filter({ hasText: "容器操作" }).first().waitFor();
  await page.keyboard.press("Enter");
  await page.waitForURL("**/docs/language/#*");
  assert.equal(await page.locator(":target").innerText(), "容器操作");
  await page.goto("/playground/");
  await text("value", "45");
  assert.equal(await page.inputValue("#fuel"), "12345678");
  await page.fill("#fuel", "18446744073709551616");
  await page.click("#run");
  await text("status", "Invalid fuel");
  await page.reload();
  await text("value", "45");
  assert.equal(await page.inputValue("#fuel"), "12345678");
  await page.fill("#fuel", "1");
  await page.click("#run");
  await text("status", "T001");
  await page.fill("#source", "fn main()->i64{missing}");
  await page.click("#check");
  await text("status", "E201");
  await page.click("#jump");
  assert.equal(
    await page.locator("#source").evaluate((el) => el.value.slice(el.selectionStart, el.selectionEnd)),
    "missing",
  );
  await page.click("#fuel-reset");
  assert.equal(await page.inputValue("#fuel"), "100000000");
  await page.setViewportSize({ width: 375, height: 780 });
  await page.click("#menu");
  await page.click('nav a[href="/docs/start/"]');
  await page.waitForURL("**/docs/start/");
  const pages = new Set([
    "/",
    "/playground/",
    ...(await page.locator("nav.sidebar a").evaluateAll((links) => links.filter(a => a.origin === location.origin).map((a) => a.pathname))),
  ]);
  assert.equal(pages.size, guides.length + 2);
  assert.ok(pages.has("/docs/stability/"));
  const ids = new Map(),
    links = [];
  for (const path of pages) {
    await page.goto(path);
    assert.ok(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
      path + " overflows on mobile",
    );
    ids.set(path, await page.locator("[id]").evaluateAll((els) => els.map((el) => el.id)));
    const local = await page
      .locator("a")
      .evaluateAll((els) =>
        els
          .filter((a) => a.origin === location.origin)
          .map((a) => [a.pathname, decodeURIComponent(a.hash.slice(1))]),
      );
    links.push(...local);
  }
  for (const [path, hash] of links) {
    assert.ok(ids.has(path) && (!hash || ids.get(path).includes(hash)), path + "#" + hash);
  }
  assert.deepEqual(errors, []);
  console.log(pages.size + " pages, " + links.length + " internal links, search and Wasm editor passed");
} finally {
  await browser.close();
  server.stop(true);
}
