<script lang="ts">
  import type { Me, NavItem } from '../lib/api';
  import { logout } from '../lib/api';
  import { link, route } from '../lib/router.svelte';
  import { theme, setMode } from '../lib/theme.svelte';

  let { me, nav }: { me: Me; nav: NavItem[] } = $props();
  let open = $state(false);

  const groups = [
    { id: 'trenink', label: 'Trénink' },
    { id: 'analyza', label: 'Analýza' },
    { id: 'sprava', label: 'Správa' },
  ] as const;
  const grouped = $derived(groups.map((g) => ({ ...g, items: nav.filter((i) => i.group === g.id) })));

  function active(item: NavItem) {
    if (item.legacy) return false;
    const here = '/app' + route.path;
    return item.href === '/app/' ? here === '/app/' : here === item.href || here.startsWith(item.href + '/');
  }

  function go(e: MouseEvent) {
    open = false;
    link(e);
  }

  const modes = [
    { id: 'system', label: 'Podle systému' },
    { id: 'light', label: 'Světlý' },
    { id: 'dark', label: 'Tmavý' },
  ] as const;
</script>

<header class="bar">
  <a class="brand" href="/app/" onclick={go}>
    <svg width="28" height="28" viewBox="0 0 28 28" aria-hidden="true"
      ><rect width="28" height="28" rx="8" fill="var(--accent)"></rect><path
        d="M7 19c3-8 6-10 7-10s2 6 7-1"
        stroke="#fff"
        stroke-width="2.4"
        fill="none"
        stroke-linecap="round"
      ></path></svg
    >
    <span class="num">runlab</span>
  </a>
  <button class="menu-btn" aria-expanded={open} aria-controls="hlavni-menu" aria-label="Menu" onclick={() => (open = !open)}>
    <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"
      ><path d="M4 7h16M4 12h16M4 17h16"></path></svg
    >
  </button>
</header>

<nav id="hlavni-menu" class={{ open }} aria-label="Hlavní menu">
  {#each grouped as g (g.id)}
    {#if g.items.length}
      <div class="group">
        <span class="label">{g.label}</span>
        {#each g.items as item (item.href)}
          <a href={item.href} onclick={item.legacy ? undefined : go} aria-current={active(item) ? 'page' : undefined} class={{ legacy: item.legacy }}>
            <span>{item.label}</span>
            {#if item.legacy}
              <svg class="ext" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-label="klasická verze"
                ><path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"></path></svg
              >
            {/if}
          </a>
        {/each}
      </div>
    {/if}
  {/each}

  <div class="foot">
    <label class="theme">
      <span class="label">Vzhled</span>
      <select value={theme.mode} onchange={(e) => setMode((e.currentTarget as HTMLSelectElement).value as 'system' | 'light' | 'dark')}>
        {#each modes as m (m.id)}<option value={m.id}>{m.label}</option>{/each}
      </select>
    </label>
    <div class="user">
      <span class="who"><b>{me.name}</b><span class="muted">{me.role}</span></span>
      <button class="btn" onclick={logout}>Odhlásit</button>
    </div>
  </div>
</nav>

<style>
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 8px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    text-decoration: none;
    color: var(--text);
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.02em;
    min-height: 44px;
  }
  .menu-btn {
    display: none;
    width: 44px;
    height: 44px;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    color: var(--text);
    cursor: pointer;
    align-items: center;
    justify-content: center;
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 16px;
    flex: 1;
    padding-top: 20px;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .group .label {
    padding: 0 12px 6px;
  }
  nav a {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 7px 12px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    text-decoration: none;
    font-size: 14px;
    font-weight: 500;
  }
  nav a:hover {
    background: var(--line-soft);
    color: var(--text);
  }
  nav a[aria-current='page'] {
    background: var(--accent-soft);
    color: var(--accent-strong);
  }
  .ext {
    color: var(--muted);
    flex: none;
  }
  .foot {
    margin-top: auto;
    border-top: 1px solid var(--line);
    padding-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .theme {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 12px;
  }
  select {
    font: inherit;
    font-size: 13px;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 6px 8px;
    min-height: 36px;
  }
  .user {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 0 0 12px;
  }
  .who {
    display: flex;
    flex-direction: column;
    font-size: 14px;
    line-height: 1.3;
    min-width: 0;
  }
  .who .muted {
    font-size: 12px;
  }

  @media (max-width: 860px) {
    .menu-btn {
      display: inline-flex;
    }
    nav {
      display: none;
      padding-top: 16px;
    }
    nav.open {
      display: flex;
    }
  }
</style>
