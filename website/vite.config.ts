import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";
import { THEME_COLORS } from "./src/lib/colors.ts";
import { LOCALES, prefixOf } from "./src/lib/locales.ts";
import { routeAt } from "./src/lib/pages.ts";
import { ZONES } from "./src/regions.ts";

const here = import.meta.dirname;

/**
 * `virtual:screenshots` is the list of files in public/screenshots. A view of
 * the showcase uses its picture as soon as the file is there, and draws the
 * window in HTML until then.
 */
function screenshots(): Plugin {
  const id = "virtual:screenshots";
  const folder = resolve(here, "public/screenshots");
  const list = () =>
    existsSync(folder) ? readdirSync(folder).filter((name) => /\.(avif|webp|png|jpe?g)$/i.test(name)) : [];
  return {
    name: "gunwale-screenshots",
    resolveId: (source) => (source === id ? `\0${id}` : undefined),
    load: (loaded) => (loaded === `\0${id}` ? `export default ${JSON.stringify(list())}` : undefined),
    configureServer(server) {
      server.watcher.add(folder);
      const reload = (path: string) => {
        if (!path.startsWith(folder)) return;
        const module = server.moduleGraph.getModuleById(`\0${id}`);
        if (module) server.moduleGraph.invalidateModule(module);
        server.ws.send({ type: "full-reload" });
      };
      server.watcher.on("add", reload).on("unlink", reload);
    },
  };
}

/**
 * Puts src/boot.js inline at `<!--boot-->`, where it runs before the first
 * paint. The dev server also writes the page and the language of the address on
 * <html>, which scripts/prerender.mjs does for the built pages.
 */
function bootScript(): Plugin {
  const prefixes = Object.fromEntries(LOCALES.map(({ id }) => [id, prefixOf(id)]));
  return {
    name: "gunwale-boot",
    transformIndexHtml: {
      order: "post",
      handler(html, context) {
        const code = readFileSync(resolve(here, "src/boot.js"), "utf8")
          .replace(/\/\*[\s\S]*?\*\/\s*/g, "")
          .replace(/^\s*\/\/.*$/gm, "")
          .replace(/^\s+/gm, "")
          .replace("__ZONES__", JSON.stringify(ZONES))
          .replace("__PREFIXES__", JSON.stringify(prefixes))
          .replace("__COLORS__", JSON.stringify(THEME_COLORS))
          .trim();
        const page = html.replace("<!--boot-->", () => `<script>${code}</script>`);
        if (!context.server) return page;
        const route = routeAt(new URL(context.originalUrl ?? "/", "http://localhost").pathname);
        return page.replace('lang="en"', `lang="${route.locale}"`).replace('data-page="home"', `data-page="${route.page}"`);
      },
    },
  };
}

export default defineConfig(({ isPreview }) => ({
  // The built site has one file for each address; only the dev server falls back to index.html.
  appType: isPreview ? "mpa" : "spa",
  plugins: [react(), tailwindcss(), screenshots(), bootScript()],
  build: {
    manifest: true,
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
  },
}));
