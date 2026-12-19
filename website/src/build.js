import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { pages } from "./guides.js";
import { landscape } from "./sky.js";

for (const font of ["space-grotesk", "jetbrains-mono"]) {
  cpSync("node_modules/@fontsource-variable/" + font + "/LICENSE", "public/" + font + "-LICENSE.txt");
}
const docs = "src/content/docs/docs";
const assets = "public/playground";
rmSync(docs, { recursive: true, force: true });
mkdirSync(docs, { recursive: true });
for (const [, slug, title, file] of pages) {
  const body = readFileSync("../" + file, "utf8")
    .replace(/^# .+\r?\n/, "")
    .replace(/(\]\(crates\/[\w-]+\/)\)(?=[\w-])/g, "$1");
  writeFileSync(docs + "/" + slug + ".md", "---\ntitle: " + title + "\n---\n" + body);
}
rmSync(assets, { recursive: true, force: true });
mkdirSync(assets, { recursive: true });
for (const file of ["app.js", "worker.js", "runtime", "sum.tyl", "types.tyl", "build.tyl", "validation.tyl", "constants.tyl"]) {
  cpSync("../web/dist/" + file, assets + "/" + file, { recursive: true });
}
writeFileSync("public/sky.svg", landscape());
