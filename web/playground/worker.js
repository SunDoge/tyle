import { createTyle, TyleError } from "./runtime/index.js";

try {
    const tyle = await createTyle();
    let program, previous;
    self.onmessage = ({ data: { action, source, fuel } }) => {
        const streams = { stdout: "", stderr: "" };
        try {
            const start = performance.now();
            let result;
            if (action === "check") {
                tyle.check(source);
            } else {
                if (source !== previous) {
                    program?.dispose();
                    previous = undefined;
                    program = tyle.compile(source);
                    previous = source;
                }
                result = program.run({
                    fuel,
                    stdout: (text) => { streams.stdout = text; },
                    stderr: (text) => { streams.stderr = text; },
                });
            }
            postMessage({ ...streams, result, elapsed: performance.now() - start });
        } catch (e) {
            if (e instanceof TyleError) postMessage({ ...streams, error: { ...e, message: e.message } });
            else postMessage({ fatal: String(e) });
        }
    };
    postMessage({ ready: true });
} catch (e) {
    postMessage({ fatal: String(e) });
}
