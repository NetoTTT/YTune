import path from "path";
import { fileURLToPath } from "url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { readFileSync } from "fs";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

// The site always shows the app version from src-tauri/tauri.conf.json (bumped on every release).
const appVersion = JSON.parse(readFileSync(path.resolve(__dirname, "../src-tauri/tauri.conf.json"), "utf-8")).version as string;

// https://vite.dev/config/
export default defineConfig({
  base: "/YTune/",
  plugins: [react(), tailwindcss()],
  define: { __APP_VERSION__: JSON.stringify(appVersion) },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "src"),
    },
  },
});
