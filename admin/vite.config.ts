import { defineConfig, type Connect } from 'vite';
import vue from '@vitejs/plugin-vue';
import Components from 'unplugin-vue-components/vite';
import { ElementPlusResolver } from 'unplugin-vue-components/resolvers';
import { fileURLToPath } from 'node:url';

const registration: Connect.NextHandleFunction = (request, _response, next) => {
  if (/^\/register\/?(?:\?|$)/.test(request.url ?? '')) request.url = '/admin/register.html';
  next();
};

export default defineConfig({
  base: '/admin/',
  resolve: { dedupe: ['vue'] },
  plugins: [
    vue(),
    Components({ dirs: [], dts: false, resolvers: [ElementPlusResolver({ importStyle: 'css' })] }),
    {
      name: 'public-registration-route',
      configureServer(server) {
        server.middlewares.use(registration);
      },
      configurePreviewServer(server) {
        server.middlewares.use(registration);
      },
    },
  ],
  build: {
    outDir: '../server/admin-dist',
    emptyOutDir: true,
    rollupOptions: { input: { admin: 'index.html', register: 'register.html' } },
  },
  server: {
    fs: {
      allow: [
        fileURLToPath(new URL('.', import.meta.url)),
        fileURLToPath(new URL('../shared/ui', import.meta.url)),
      ],
    },
    port: 1430,
    strictPort: true,
    proxy: { '/v1': { target: process.env.PMMAN_ADMIN_API ?? 'http://127.0.0.1:18080' } },
  },
});
