<script lang="ts">
  import { loadMe, get, type Me, type NavItem } from './lib/api';
  import { route } from './lib/router.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import Prehled from './routes/Prehled.svelte';
  import NotFound from './routes/NotFound.svelte';

  const ready = Promise.all([loadMe(), get<NavItem[]>('/api/v1/nav')]);

  const pages: Record<string, typeof Prehled> = { '/': Prehled };
  const Page = $derived(pages[route.path] ?? NotFound);
</script>

{#await ready}
  <div class="loading" aria-busy="true">Načítám…</div>
{:then [me, nav]}
  <div class="shell">
    <aside><Sidebar me={me as Me} nav={nav as NavItem[]} /></aside>
    <main><Page {me} /></main>
  </div>
{:catch e}
  <div class="loading" role="alert">Aplikaci se nepodařilo načíst: {e.message}</div>
{/await}

<style>
  .shell {
    display: flex;
    min-height: 100vh;
  }
  aside {
    flex: 0 0 248px;
    background: var(--surface);
    border-right: 1px solid var(--line);
    padding: 20px 16px 16px;
    display: flex;
    flex-direction: column;
    position: sticky;
    top: 0;
    height: 100vh;
    overflow-y: auto;
  }
  main {
    flex: 1;
    min-width: 0;
    padding: 28px clamp(16px, 3vw, 40px) 48px;
    max-width: 1220px;
  }
  .loading {
    padding: 48px;
    color: var(--muted);
  }
  @media (max-width: 860px) {
    .shell {
      flex-direction: column;
    }
    aside {
      position: static;
      height: auto;
      flex: none;
      padding: 12px 16px;
      border-right: 0;
      border-bottom: 1px solid var(--line);
    }
  }
</style>
