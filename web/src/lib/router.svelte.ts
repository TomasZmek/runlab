// Jednoduché směrování v aplikaci pod /app (History API, bez knihovny).

const BASE = '/app';

function currentPath(): string {
  const p = location.pathname.startsWith(BASE) ? location.pathname.slice(BASE.length) : '/';
  return p || '/';
}

export const route = $state({ path: currentPath(), search: location.search });

/** Přejde na cestu v aplikaci (`/aktivity?typ=beh`), bez načtení stránky. `replace` = bez nového záznamu v historii. */
export function navigate(path: string, { replace = false, scroll = true } = {}) {
  const url = new URL(BASE + path, location.origin);
  if (replace) history.replaceState(null, '', url);
  else history.pushState(null, '', url);
  route.path = url.pathname.slice(BASE.length) || '/';
  route.search = url.search;
  if (scroll) window.scrollTo(0, 0);
}

addEventListener('popstate', () => {
  route.path = currentPath();
  route.search = location.search;
});

/** Odkaz uvnitř aplikace: `<a href="/app/x" onclick={link}>`. Ctrl/klik prostředním tlačítkem otevře nový panel. */
export function link(e: MouseEvent) {
  const a = e.currentTarget as HTMLAnchorElement;
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  const url = new URL(a.href);
  if (url.origin !== location.origin || !url.pathname.startsWith(BASE + '/')) return;
  e.preventDefault();
  navigate(url.pathname.slice(BASE.length) + url.search);
}

/** Najde stránku podle vzoru (`/aktivity/:id`) a vrátí její parametry. */
export function match(pattern: string, path: string): Record<string, string> | null {
  const a = pattern.split('/');
  const b = path.replace(/\/$/, '').split('/');
  if (pattern === '/' ) return path === '/' ? {} : null;
  if (a.length !== b.length) return null;
  const params: Record<string, string> = {};
  for (let i = 0; i < a.length; i++) {
    if (a[i].startsWith(':')) params[a[i].slice(1)] = decodeURIComponent(b[i]);
    else if (a[i] !== b[i]) return null;
  }
  return params;
}
