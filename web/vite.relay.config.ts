import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { mkdirSync, writeFileSync } from "node:fs";
import { defineConfig, type Plugin } from "vite";

// El relay sirve una sola página: el JS y el CSS van adentro del HTML.
const singleFile: Plugin = {
  name: "pagina-unica",
  enforce: "post",
  generateBundle(_, bundle) {
    let js = "", css = "";
    for (const [name, file] of Object.entries(bundle)) {
      if (file.type === "chunk") js += file.code;
      else if (name.endsWith(".css")) css += file.source.toString();
      delete bundle[name];
    }
    const html = `<!doctype html>
<html lang="es" data-theme="dark">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no" />
<title>LapiDesk Web</title>
<style>${css.replaceAll("</style", "<\\/style")}</style>
</head>
<body>
<div id="root"></div>
<script type="module">${js.replaceAll("</script", "<\\/script")}</script>
</body>
</html>
`;
    mkdirSync("../crates/lapidesk-relay/ui", { recursive: true });
    writeFileSync("../crates/lapidesk-relay/ui/index.html", html);
  },
};

export default defineConfig({
  plugins: [react(), tailwindcss(), singleFile],
  publicDir: false,
  build: { target: "es2022", modulePreload: false, rollupOptions: { input: "src/relay/main.tsx", output: { codeSplitting: false } }, outDir: "node_modules/.relay", emptyOutDir: true },
});
