const $ = (id) => document.getElementById(id);
const source = $("source"),
    sample = $("sample"),
    fuel = $("fuel");
const defaultFuel = "100000000";
const storageKey = "tyle.playground.fuel";
const validFuel = (value) => /^\d{1,20}$/.test(value) && BigInt(value) <= 2n ** 64n - 1n;
for (const value of ["1000000", "10000000", defaultFuel, "1000000000"]) {
    $("budgets").append(new Option(BigInt(value).toLocaleString(), value));
}
function restoreFuel() {
    let saved;
    try {
        saved = localStorage.getItem(storageKey);
    } catch {
        // Storage may be unavailable in embedded or private browsing contexts.
    }
    fuel.value = validFuel(saved) ? saved : defaultFuel;
    fuel.removeAttribute("aria-invalid");
}
function saveFuel() {
    const valid = validFuel(fuel.value);
    fuel.setAttribute("aria-invalid", String(!valid));
    if (!valid) return;
    try {
        if (fuel.value === defaultFuel) localStorage.removeItem(storageKey);
        else localStorage.setItem(storageKey, fuel.value);
    } catch {
        // The current page can still use the selected budget.
    }
}
restoreFuel();
window.addEventListener("pageshow", (event) => {
    if (event.persisted) restoreFuel();
});
fuel.oninput = saveFuel;
$("fuel-reset").onclick = () => {
    fuel.value = defaultFuel;
    saveFuel();
};
const drafts = new Map();
let worker,
    timer,
    ready = false,
    initial = true,
    examples;

function position() {
    const rows = source.value.slice(0, source.selectionStart).split("\n");
    $("position").textContent = `Ln ${rows.length}, Col ${Array.from(rows.at(-1)).length + 1}`;
}
function sync() {
    $("lines").scrollTop = $("paint").scrollTop = source.scrollTop;
    $("paint").scrollLeft = source.scrollLeft;
}
function render() {
    const text = source.value;
    const lines = text.split("\n").length;
    $("lines").textContent = Array.from({ length: lines }, (_, i) => i + 1).join("\n") + "\n ";
    // Mirror plain text, never inject script text as HTML.
    const tokens =
        /(\/\/[^\n]*)|("(?:\\.|[^"\\\n])*"?)|\b(fn|let|mut|return|while|for|in|if|else|const|enum|struct|match|pub|true|false)\b|\b(i64|u64|bool|type|str|f64|[A-Z]\w*)\b|\b(\d+)|\b(\w+)(?=\()/g;
    const parts = [];
    let offset = 0;
    for (const m of text.matchAll(tokens)) {
        const span = document.createElement("span");
        span.className = ["comment", "str", "kw", "ty", "num", "fn"][m.slice(1).findIndex(Boolean)];
        span.textContent = m[0];
        parts.push(text.slice(offset, m.index), span);
        offset = m.index + m[0].length;
        if (parts.length >= 10000) break;
    }
    $("paint").replaceChildren(...parts, text.slice(offset) + "\n ");
    sync();
    position();
    output("Ready to run");
}
function output(status, value = "", error = false) {
    document.querySelector("aside").classList.toggle("error", error);
    $("status").textContent = status;
    $("value").textContent = value;
    $("time").textContent = "";
    $("jump").hidden = true;
}
function controls() {
    const busy = Boolean(timer);
    $("state").textContent = busy
        ? "Working…"
        : ready
          ? "WebAssembly · Local worker"
          : "Loading runtime…";
    $("state").classList.toggle("ready", ready);
    $("run").textContent = busy ? "■ Stop" : "▶ Run";
    $("run").disabled = !examples;
    $("check").disabled = busy || !ready || !examples;
    source.readOnly = busy || !examples;
    sample.disabled = $("reset").disabled = busy || !examples;
    fuel.disabled = $("fuel-reset").disabled = busy;
}
function finish() {
    clearTimeout(timer);
    timer = null;
    controls();
}
function start() {
    worker?.terminate();
    ready = false;
    finish();
    const current = (worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" }));
    function failed(message) {
        if (current !== worker) return;
        current.terminate();
        ready = false;
        finish();
        $("state").textContent = "Worker offline";
        $("run").textContent = "Retry";
        output("Runtime error", message, true);
    }
    current.onerror = (e) => failed(e.message || "Could not load worker");
    current.onmessage = ({ data }) => {
        if (current !== worker) return;
        if (data.fatal) return failed(data.fatal);
        if (data.ready) {
            ready = true;
            controls();
            if (initial && examples) execute("run");
            return;
        }
        finish();
        const { error, result, elapsed, stdout, stderr } = data;
        const log = [stdout, stderr && "stderr: " + stderr]
            .filter(Boolean)
            .join(stdout?.endsWith("\n") ? "" : "\n");
        const withLog = (value) => (log ? log + (log.endsWith("\n") ? "" : "\n") + value : value);
        if (error) {
            output(error.code, withLog(error.message), true);
            const jump = $("jump");
            jump.hidden = false;
            jump.textContent = `Line ${error.line}, column ${error.column} ↗`;
            jump.onclick = () => {
                source.focus();
                source.setSelectionRange(error.from, error.to);
                source.scrollTop =
                    (error.line - 2) * parseFloat(getComputedStyle(source).lineHeight);
            };
        } else {
            if (!result) output("Check passed");
            else if (result.type === "void" && log) output("Output", log);
            else {
                const v = result.value;
                const text =
                    v === null
                        ? "()"
                        : typeof v === "string" && result.type !== "type"
                          ? JSON.stringify(v)
                          : Object.is(v, -0)
                            ? "-0"
                            : String(v);
                output("Returned · " + result.type, withLog(text));
            }
            $("time").textContent = elapsed.toFixed(2) + " ms";
        }
    };
}
function execute(action) {
    if (!examples) return;
    if (timer) {
        output("Stopped");
        return start();
    }
    if (!ready) return start();
    initial = false;
    if (action === "run" && !validFuel(fuel.value)) {
        return output("Invalid fuel", "Enter an unsigned 64-bit integer.", true);
    }
    output(action === "run" ? "Running…" : "Checking…");
    timer = setTimeout(() => {
        output("Time limit", "Worker stopped after 5 seconds.", true);
        start();
    }, 5000);
    controls();
    worker.postMessage({
        action,
        source: source.value,
        fuel: action === "run" ? BigInt(fuel.value) : 0n,
    });
}
function select() {
    source.value = drafts.get(sample.value) ?? examples.get(sample.value);
    source.setSelectionRange(0, 0);
    source.scrollTop = source.scrollLeft = 0;
    render();
}
source.oninput = () => {
    initial = false;
    drafts.set(sample.value, source.value);
    render();
};
source.onscroll = sync;
source.onselectionchange = position;
sample.onchange = select;
$("reset").onclick = () => {
    drafts.delete(sample.value);
    select();
};
$("run").onclick = () => execute("run");
$("check").onclick = () => execute("check");
document.onkeydown = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter" && !e.repeat) {
        e.preventDefault();
        execute("run");
    }
};
start();
try {
    examples = new Map(
        await Promise.all(
            Array.from(sample.options, async ({ value }) => {
                const response = await fetch(new URL(value, import.meta.url));
                if (!response.ok) throw new Error(value);
                return [value, await response.text()];
            }),
        ),
    );
    select();
    controls();
    if (ready && initial) execute("run");
} catch (e) {
    output("Cannot load examples", String(e), true);
}
