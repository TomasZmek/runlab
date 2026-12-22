import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// Aplikace běží pod /app; při vývoji (`npm run dev`) jde API a přihlášení na běžící runlab.
const backend = process.env.RUNLAB_URL ?? 'http://127.0.0.1:8080';
const proxied = ['/api', '/login', '/odhlasit', '/sync', '/m', '/aktivity', '/activities', '/kalendar', '/plan', '/zavody', '/moduly', '/joby', '/ucet', '/uzivatele', '/tokeny', '/audit'];

export default defineConfig({
  base: '/app/',
  plugins: [svelte()],
  server: { proxy: Object.fromEntries(proxied.map((p) => [p, backend])) },
  build: { outDir: 'dist', emptyOutDir: true, sourcemap: false },
});
