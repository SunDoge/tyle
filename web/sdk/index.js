import init, { Program, check as checkModule } from "./core.js";

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
const MAX_BYTES = 1 << 20;

export class TyleError extends Error {
    constructor({ code, message, start, end }, source) {
        super(message);
        this.name = "TyleError";
        this.code = code;
        this.start = start;
        this.end = end;
        // Native spans count UTF-8 bytes. DOM selections count UTF-16 code units.
        const bytes = encoder.encode(source);
        const prefix = decoder.decode(bytes.subarray(0, start));
        this.from = prefix.length;
        this.to = this.from + decoder.decode(bytes.subarray(start, end)).length;
        this.line = prefix.split("\n").length;
        this.column = Array.from(prefix.slice(prefix.lastIndexOf("\n") + 1)).length + 1;
    }
}

function sourceText(source) {
    if (typeof source !== "string") throw new TypeError("Expected Tyle source text");
    if (source.length > MAX_BYTES || encoder.encode(source).length > MAX_BYTES) {
        throw new TyleError(
            { code: "E002", message: "Source exceeds 1 MiB", start: 0, end: 0 },
            "",
        );
    }
    if (/[\uD800-\uDFFF]/u.test(source)) throw new TypeError("Unpaired UTF-16 surrogate");
    return source;
}

function invoke(source, fn) {
    try {
        return fn();
    } catch (e) {
        if (typeof e !== "string") throw e;
        throw new TyleError(JSON.parse(e), source);
    }
}

function decode(result) {
    const { type, value } = JSON.parse(result);
    switch (type) {
        case "i64":
        case "u64":
            return { type, value: BigInt(value) };
        case "i8":
        case "i16":
        case "i32":
        case "u8":
        case "u16":
        case "u32":
        case "f32":
        case "f64":
            return {
                type,
                value: value === "inf" ? Infinity : value === "-inf" ? -Infinity : Number(value),
            };
        case "bytes": {
            const bytes = new Uint8Array(value.length / 2);
            for (let i = 0; i < bytes.length; ++i)
                bytes[i] = parseInt(value.slice(2 * i, 2 * i + 2), 16);
            return { type, value: bytes };
        }
        default:
            return { type, value };
    }
}

function budget(fuel = 1_000_000) {
    if (typeof fuel === "number" && Number.isSafeInteger(fuel)) fuel = BigInt(fuel);
    if (typeof fuel !== "bigint" || fuel < 0n || fuel > 0xffff_ffff_ffff_ffffn) {
        throw new RangeError("Fuel must be a non-negative safe integer or u64 bigint");
    }
    return fuel;
}

function check(source) {
    sourceText(source);
    invoke(source, () => checkModule(source));
}

function compile(source) {
    sourceText(source);
    let program = invoke(source, () => new Program(source));
    return {
        run({ fuel, stdout, stderr } = {}) {
            if (!program) throw new Error("Program has been disposed");
            const limit = budget(fuel);
            for (const sink of [stdout, stderr]) {
                if (sink !== undefined && typeof sink !== "function") {
                    throw new TypeError("Output handlers must be functions");
                }
            }
            // Pull both buffers before host callbacks can re-enter or dispose the program.
            let result, failure;
            try {
                result = invoke(source, () => program.run(limit, !!stdout, !!stderr));
            } catch (e) {
                if (!(e instanceof TyleError)) throw e;
                failure = e;
            }
            const out = stdout && program.take_stdout();
            const err = stderr && program.take_stderr();
            if (out) stdout(out);
            if (err) stderr(err);
            if (failure) throw failure;
            return decode(result);
        },
        dispose() {
            program?.free();
            program = null;
        },
    };
}

function run(source, options) {
    const program = compile(source);
    try {
        return program.run(options);
    } finally {
        program.dispose();
    }
}

let initialized;
async function load() {
    const url = new URL("core_bg.wasm", import.meta.url);
    const module_or_path =
        url.protocol === "file:" && globalThis.process?.versions?.node
            ? await (await import("node:fs/promises")).readFile(url)
            : url;
    await init({ module_or_path });
    return Object.freeze({ check, compile, run });
}

export function createTyle() {
    initialized ??= load().catch((error) => {
        initialized = null;
        throw error;
    });
    return initialized;
}
