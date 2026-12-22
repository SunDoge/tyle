const assert = require("node:assert/strict");
const { chromium } = require("playwright");

(async () => {
    const browser = await chromium.launch({ executablePath: process.env.CHROME });
    try {
        const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
        page.setDefaultTimeout(5000);
        const errors = [];
        page.on("pageerror", (e) => errors.push(e.message));
        await page.goto(process.env.URL_BASE || "http://127.0.0.1:8723/");
        const expectText = (selector, text) =>
            page.waitForFunction(
                ([s, t]) => document.querySelector(s).textContent === t,
                [selector, text],
            );
        await expectText("#value", "45");
        if (process.env.SCREENSHOT) await page.screenshot({ path: process.env.SCREENSHOT });
        await page.fill("#source", 'fn main(){println("hello");eprint("ok");}');
        await page.click("#run");
        await expectText("#value", "hello\nstderr: ok");
        await page.fill("#fuel", "1");
        await page.click("#run");
        await expectText("#status", "T001");
        await page.fill("#source", 'fn main()->i64{let s="🌍"; missing}');
        await page.click("#check");
        await expectText("#status", "E201");
        await page.click("#jump");
        assert.equal(
            await page.$eval("#source", (s) => s.value.slice(s.selectionStart, s.selectionEnd)),
            "missing",
        );
        await page.fill("#fuel", "18446744073709551615");
        await page.fill("#source", "fn main(){while true{}}");
        await page.click("#run");
        await expectText("#run", "■ Stop");
        await page.click("#run");
        await expectText("#status", "Stopped");
        await page.selectOption("#sample", "types.tyl");
        await page.click("#check");
        await expectText("#status", "Check passed");
        await page.keyboard.press("Control+Enter");
        await expectText("#value", "true");
        await page.setViewportSize({ width: 375, height: 740 });
        assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
        await page.selectOption("#sample", "sum.tyl");
        await page.click("#reset");
        await page.click("#run");
        await expectText("#value", "45");
        assert.deepEqual(errors, []);
        console.log("Browser tests passed");
    } finally {
        await browser.close();
    }
})();
