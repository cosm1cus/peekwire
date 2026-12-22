import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1430, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  // The oldest web views Tauri runs on: macOS 13 and WebKitGTK 2.40.
  build: { target: ["safari16.4", "chrome111"], chunkSizeWarningLimit: 1000 },
});
