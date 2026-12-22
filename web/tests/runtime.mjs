import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createTyle, TyleError } from "../dist/runtime/index.js";

const [tyle, second] = await Promise.all([createTyle(), createTyle()]);
const code = (code) => (e) => e instanceof TyleError && e.code === code;
test("concurrent init, real examples and library entry points", async () => {
    assert.equal(tyle, second);
    for (const [file, value] of Object.entries({
        types: true,
        sum: 45n,
        build: 7n,
        validation: "Ada",
        constants: 42n,
    })) {
        const source = await readFile(
            new URL("../../examples/" + file + ".tyl", import.meta.url),
            "utf8",
        );
        assert.equal(tyle.run(source).value, value);
    }
    const lib = "fn plus(x:i64)->i64{x+1}";
    tyle.check(lib);
    assert.throws(() => tyle.compile(lib), code("E207"));
});
test("preserve typed results across the JS boundary", () => {
    for (const [type, expr, value] of [
        ["i64", "-9223372036854775808", -9223372036854775808n],
        ["u64", "18446744073709551615u64", 18446744073709551615n],
        ["i32", "-45", -45],
        ["u8", "255", 255],
        ["type", "type_of(42)", "i64"],
        ["f64", "-0.0", -0],
        ["f32", "0.0/0.0", NaN],
        ["f64", "1.0/0.0", Infinity],
        ["f32", "-1.0/0.0", -Infinity],
        ["bytes", '"🌍".bytes()', new TextEncoder().encode("🌍")],
        ["str", '"你好"', "你好"],
        ["atom", '"key".intern()', "key"],
        ["void", "", null],
    ])
        assert.deepEqual(tyle.run("fn main()->" + type + "{" + expr + "}"), { type, value });
    assert.throws(() => tyle.run("fn main()->Option<i64>{.None}"), code("W001"));
});
test("trap, recovery, bounded fuel, no host permissions", () => {
    const p = tyle.compile('fn main()->str{"hello"+"!"}');
    assert.throws(() => p.run({ fuel: 0 }), code("T001"));
    for (let i = 0; i < 100; i++) assert.equal(p.run({ fuel: 100n }).value, "hello!");
    for (const fuel of [-1, 0.5, Number.MAX_SAFE_INTEGER + 1, 2n ** 64n])
        assert.throws(() => p.run({ fuel }), RangeError);
    p.dispose();
    p.dispose();
    assert.throws(() => p.run(), /disposed/);
    assert.throws(() => tyle.run("fn main()->i64{1/0}"), code("T006"));
    assert.throws(() => tyle.run("fn main(){while true{}}", { fuel: 100 }), code("T001"));
    assert.throws(() => tyle.run("import fn read()->str; fn main()->str{read()}"), code("T013"));
    assert.throws(() => tyle.run('fn main()->bool{build::action("a","b")}'), code("T013"));
});
test("diagnostics preserve byte ranges and DOM selections", () => {
    const source = 'fn main()->i64{\n let x="🦀"; missing\n}';
    assert.throws(
        () => tyle.check(source),
        (e) => {
            assert.ok(code("E201")(e));
            assert.equal(e.line, 2);
            assert.equal(e.column, 13);
            assert.equal(source.slice(e.from, e.to), "missing");
            assert.equal(Buffer.from(source).subarray(e.start, e.end).toString(), "missing");
            return true;
        },
    );
    assert.throws(() => tyle.check("🌍".repeat(262145)), code("E002"));
    assert.throws(() => tyle.check("\ud800"), TypeError);
});

test("bounded output is opt-in per stream, per run and retained on traps", () => {
    const p = tyle.compile('fn main(){print("你好");println("!");eprint("err");}');
    const events = [];
    const stdout = (s) => events.push(s);
    assert.throws(() => p.run({ stdout }), TyleError);
    assert.deepEqual(events, []);
    assert.deepEqual(p.run({ stdout, stderr: stdout }), { type: "void", value: null });
    assert.throws(() => p.run(), TyleError);
    p.dispose();
    assert.throws(() => tyle.run('fn main()->i64 {println("before");1/0}', {stdout}), TyleError);
    assert.deepEqual(events, ["你好!\n", "err", "before\n"]);
    const full = "x".repeat(65536);
    assert.throws(() => tyle.run(`fn main(){print("${full}");print("!");}`, {stdout}),
        (e) => e.code === "T015");
    assert.equal(events.at(-1), full);
});
