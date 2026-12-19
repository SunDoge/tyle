import { commandRun } from "anvix/core";
import { bun } from "anvix/bun";

const site = bun.project();
// Markdown, examples and the WebAssembly workspace live outside this package.
// Always regenerate the static pages. Cargo caches the Rust build separately.
const build = site.task("build", { cache: false, outputs: ["dist/**"] });
site.task("test", { deps: [build], cache: false });
site.service("dev");
site.service("preview", { deps: [build] });
commandRun({ name: "deploy", tool: "cf", args: ["deploy", "dist"], deps: [":build"] });
