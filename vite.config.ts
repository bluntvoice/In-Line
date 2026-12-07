import { readFileSync } from "node:fs";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { selectVersionChangelog } from "./src/lib/version-changelog";

const readSource = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
const changelog = selectVersionChangelog(
  readSource("./CHANGELOG.md"),
  JSON.parse(readSource("./package.json")).version,
  JSON.parse(readSource("./src-tauri/tauri.conf.json")).version,
);

export default defineConfig({
  plugins: [react()],
  define: { __VERSION_CHANGELOG__: JSON.stringify(changelog) },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "127.0.0.1"
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
    target: "es2021"
  }
});
