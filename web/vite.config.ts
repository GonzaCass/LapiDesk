import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// El resultado queda en ../crates/lapidesk/ui y cargo lo mete adentro del .exe con rust-embed.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  build: {
    outDir: "../crates/lapidesk/ui",
    emptyOutDir: true,
    target: "chrome120",
    modulePreload: false,
    rollupOptions: { output: { entryFileNames: "app.js", assetFileNames: "app[extname]", codeSplitting: false } },
  },
});
