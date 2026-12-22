<script lang="ts">
  // Jednoduchý graf časové řady: čára nebo sloupce, volitelné pásmo normálu, popisek při najetí.
  type Point = { x: string; y: number | null };
  let {
    points,
    fmt = (v: number) => String(Math.round(v)),
    xfmt = (x: string) => x,
    kind = 'line',
    invert = false,
    color = 'var(--accent)',
    band = null,
    height = 160,
    label,
  }: {
    points: Point[];
    fmt?: (v: number) => string;
    xfmt?: (x: string) => string;
    kind?: 'line' | 'bar';
    invert?: boolean;
    color?: string;
    band?: [number, number] | null;
    height?: number;
    label: string;
  } = $props();

  let width = $state(600);
  let hover = $state<number | null>(null);
  const PAD = { top: 10, bottom: 22, left: 44, right: 6 };
  const plotW = $derived(Math.max(10, width - PAD.left - PAD.right));
  const plotH = $derived(height - PAD.top - PAD.bottom);
  const vals = $derived(points.map((p) => p.y).filter((v): v is number => v != null));
  const range = $derived.by(() => {
    if (!vals.length) return { lo: 0, hi: 1 };
    let lo = Math.min(...vals, ...(band ?? []));
    let hi = Math.max(...vals, ...(band ?? []));
    if (kind === 'bar') lo = 0;
    if (hi - lo < 1e-9) [lo, hi] = [lo - 1, hi + 1];
    const pad = kind === 'bar' ? 0 : (hi - lo) * 0.1;
    return { lo: lo - pad, hi: hi + pad };
  });
  const slot = $derived(plotW / Math.max(1, points.length));
  const px = (i: number) => PAD.left + (kind === 'bar' ? (i + 0.5) * slot : points.length > 1 ? (i / (points.length - 1)) * plotW : plotW / 2);
  const py = (v: number) => {
    const t = (v - range.lo) / (range.hi - range.lo);
    return PAD.top + (invert ? t : 1 - t) * plotH;
  };
  const path = $derived.by(() => {
    let d = '';
    let open = false;
    points.forEach((p, i) => {
      if (p.y == null) return void (open = false);
      d += (open ? 'L' : 'M') + px(i).toFixed(1) + ' ' + py(p.y).toFixed(1);
      open = true;
    });
    return d;
  });
  // kulaté hodnoty osy: krok 1, 2, 2,5 nebo 5 × 10^n, asi 3–4 čáry
  const grid = $derived.by(() => {
    const span = range.hi - range.lo;
    const raw = span / 3;
    const mag = 10 ** Math.floor(Math.log10(raw));
    const step = [1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => span / s <= 4) ?? 10 * mag;
    const out: number[] = [];
    for (let v = Math.ceil(range.lo / step) * step; v <= range.hi + 1e-9; v += step) out.push(+v.toFixed(10));
    return out.length ? out : [range.lo];
  });
  const every = $derived(Math.max(1, Math.ceil(points.length / Math.max(2, Math.floor(plotW / 70)))));
  const tip = $derived(hover == null ? null : points[hover]);
  const barW = $derived(Math.max(2, Math.min(28, slot * 0.7)));

  function onmove(e: PointerEvent) {
    const r = (e.currentTarget as SVGElement).getBoundingClientRect();
    const x = e.clientX - r.left;
    let best = 0;
    for (let i = 1; i < points.length; i++) if (Math.abs(px(i) - x) < Math.abs(px(best) - x)) best = i;
    hover = x < PAD.left - 4 ? null : best;
  }
</script>

<div class="wrap" bind:clientWidth={width}>
  {#if !vals.length}
    <p class="muted empty">Zatím žádná data.</p>
  {:else}
    <svg {width} {height} role="img" aria-label={label} onpointermove={onmove} onpointerleave={() => (hover = null)}>
      {#if band}
        <rect x={PAD.left} width={plotW} y={Math.min(py(band[0]), py(band[1]))} height={Math.abs(py(band[0]) - py(band[1]))} class="band" />
      {/if}
      {#each grid as g, i (i)}
        <line class="grid" x1={PAD.left} x2={width - PAD.right} y1={py(g)} y2={py(g)} />
        <text class="axis" x={PAD.left - 6} y={py(g) + 4} text-anchor="end">{fmt(g)}</text>
      {/each}
      {#if kind === 'bar'}
        {#each points as p, i (p.x)}
          {#if p.y != null && p.y > 0}
            <rect x={px(i) - barW / 2} y={py(p.y)} width={barW} height={Math.max(0, py(range.lo) - py(p.y))} rx="2" fill={color} opacity={hover == null || hover === i ? 1 : 0.45} />
          {/if}
        {/each}
      {:else}
        <path d={path} fill="none" stroke={color} stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
        {#if points.length <= 40}
          {#each points as p, i (p.x)}
            {#if p.y != null}<circle cx={px(i)} cy={py(p.y)} r="2.5" fill={color} />{/if}
          {/each}
        {/if}
      {/if}
      {#each points as p, i (p.x)}
        {#if i % every === 0}
          <text class="axis" x={px(i)} y={height - 6} text-anchor="middle">{xfmt(p.x)}</text>
        {/if}
      {/each}
      {#if hover != null}
        <line class="cursor" x1={px(hover)} x2={px(hover)} y1={PAD.top} y2={height - PAD.bottom} />
        {#if tip && tip.y != null && kind === 'line'}<circle cx={px(hover)} cy={py(tip.y)} r="4.5" fill={color} stroke="var(--surface)" stroke-width="2" />{/if}
      {/if}
    </svg>
    {#if hover != null && tip}
      <div class="tip" style:left="{Math.min(Math.max(px(hover), 70), width - 70)}px">
        <span class="muted">{xfmt(tip.x)}</span> <b>{tip.y == null ? '–' : fmt(tip.y)}</b>
      </div>
    {/if}
  {/if}
</div>

<style>
  .wrap {
    position: relative;
    min-width: 0;
  }
  svg {
    display: block;
    /* graf se smí zúžit pod počáteční šířku, jinak by roztáhl mřížku na telefonu */
    max-width: 100%;
    cursor: crosshair;
  }
  .grid {
    stroke: var(--line-soft);
  }
  .band {
    fill: color-mix(in srgb, var(--ok) 10%, transparent);
  }
  .cursor {
    stroke: var(--text);
    opacity: 0.3;
  }
  .axis {
    font-size: 11px;
    fill: var(--muted);
    font-family: var(--font-num);
  }
  .tip {
    position: absolute;
    top: -6px;
    transform: translateX(-50%);
    background: var(--text);
    color: var(--surface);
    font-size: 0.75rem;
    padding: 3px 8px;
    border-radius: 6px;
    pointer-events: none;
    white-space: nowrap;
  }
  .tip .muted {
    color: inherit;
    opacity: 0.7;
  }
  .tip b {
    font-family: var(--font-num);
  }
  .empty {
    font-size: 0.875rem;
    margin: 12px 0;
  }
</style>
