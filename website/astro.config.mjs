import { unified } from "@astrojs/markdown-remark";
import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import tailwindcss from "@tailwindcss/vite";
import { visit } from "unist-util-visit";
import { basename, dirname, join } from "node:path";
import { existsSync } from "node:fs";
import { pages } from "./src/guides.js";

const guideURL = slug => slug === "index" ? "/docs/" : "/docs/" + slug + "/";
function repositoryLinks() {
  return (tree, file) => {
    const source = pages.find(([,slug]) => slug === basename(file.path, ".md"))?.[3];
    if (!source) return;
    visit(tree, ["link", "image", "definition"], (node) => {
      if (/^(?:#|\/|\w+:)/.test(node.url)) return;
      const [path, hash] = node.url.split("#");
      const target = join(dirname(source), path);
      if (target.startsWith("..") || !existsSync("../" + target))
        throw Error(source + " links to " + target);
      const guide = pages.find(([, , , name]) => name === target);
      const href = guide ? guideURL(guide[1]) :
        "https://github.com/SunDoge/tyle/" + (node.type === "image" ? "raw" : "blob") + "/main/" + target;
      node.url = href + (hash ? "#" + hash : "");
    });
  };
}

export default defineConfig({
  site: "https://tyle.naiwa.dev",
  trailingSlash: "always",
  vite: { plugins: [tailwindcss()] },
  markdown: { processor: unified({ remarkPlugins: [repositoryLinks] }) },
  integrations: [starlight({
    title: "Tyle",
    expressiveCode: { shiki: { langAlias: { tyl: "rust", tyle: "rust", ebnf: "text" } } },
    favicon: "/tyle.svg",
    logo: { src: "./public/tyle.svg" },
    locales: { root: { label: "简体中文", lang: "zh-CN" } },
    social: [{ icon: "github", label: "GitHub", href: "https://github.com/SunDoge/tyle" }],
    customCss: ["./src/docs.css"],
    sidebar: [
      {label:"Playground", link:"/playground/"},
      ...Object.entries(Object.groupBy(pages, ([group]) => group)).map(([label, guides]) => ({
        label, items: guides.map(([,slug,title]) => ({ label:title, link:guideURL(slug) })),
      })),
    ],
  })],
});
