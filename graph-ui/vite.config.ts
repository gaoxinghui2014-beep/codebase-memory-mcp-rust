/// <reference types="vitest/config" />
import { defineConfig } from "vitest/config";
import type { ProxyOptions } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import path from "path";

const uiBackendOrigin = "http://127.0.0.1:9749";
const uiDevOrigins = new Set([
  "http://127.0.0.1:5173",
  "http://localhost:5173",
]);
const uiBackendProxy = (): ProxyOptions => ({
  target: uiBackendOrigin,
  changeOrigin: true,
  // The backend deliberately accepts only its own exact loopback authority.
  // Reject foreign browser origins before normalizing the trusted Vite origin.
  headers: { Origin: uiBackendOrigin },
  bypass(req, res) {
    const origin = req.headers.origin;
    if (origin !== undefined && !uiDevOrigins.has(origin)) {
      // `res` is undefined for WebSocket upgrade requests — those cannot be
      // rejected here, so let the proxy handle them.
      if (!res) return false;
      res.writeHead(403, { "Content-Type": "application/json" });
      res.end('{"error":"forbidden origin"}');
      return false;
    }
  },
});

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  test: {
    environment: "jsdom",
    globals: true,
    exclude: ["e2e/**", "node_modules/**"],
  },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    sourcemap: false,
    rollupOptions: {
      output: {
        // F4.2: three.js 3D 栈独立 chunk（首屏不加载，GraphTab lazy 时才拉取）。
        manualChunks: {
          "three-vendor": ["three", "three-stdlib", "@react-three/fiber", "@react-three/drei", "@react-three/postprocessing", "postprocessing"],
          "vendor-react": ["react", "react-dom", "react-router-dom", "zustand"],
        },
      },
    },
  },
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      "/rpc": uiBackendProxy(),
      "/api": uiBackendProxy(),
    },
  },
});
