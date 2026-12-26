<script lang="ts">
  import type { Streams } from '../lib/types';
  import { clock, num } from '../lib/format';

  let { s, hover = $bindable(null) }: { s: Streams; hover?: number | null } = $props();

  type Series = { key: string; title: string; values: (number | null)[]; fmt: (v: number) => string; unit: string; invert?: boolean; color: string; area?: boolean };

  const byDist = $derived(!!s.distance_m);
  const x = $derived.by(() => {
    if (!s.distance_m) return s.t;
    let last = 0;
    return s.distance_m.map((d) => (last = d ?? last));
  });
  const xMax = $derived(Math.max(1, x[x.length - 1] ?? 1));

  const has = (v: (number | null)[]) => v.some((x) => x != null);
  const series = $derived(
    (
      [
        { key: 'pace', title: 'Tempo', values: s.pace, fmt: (v: number) => clock(v), unit: '/km', invert: true, color: 'var(--accent)' },
        { key: 'hr', title: 'Tep', values: s.hr, fmt: (v: number) => num(v), unit: 'tep/min', color: 'var(--bad)' },
        { key: 'elevation', title: 'Výška', values: s.elevation, fmt: (v: number) => num(v), unit: 'm n. m.', color: 'var(--muted)', area: true },
        { key: 'cadence', title: 'Kadence', values: s.cadence, fmt: (v: number) => num(v), unit: 'kr/min', color: 'var(--info)' },
      ] as Series[]
    ).filter((x) => has(x.values)),
  );

  let width = $state(600);
  const H = 120;
  const PAD = { top: 8, bottom: 6, left: 52, right: 8 };
  const plotW = $derived(Math.max(10, width - PAD.left - PAD.right));
  const px = (v: number) => PAD.left + (v / xMax) * plotW;

  function range(v: (number | null)[], invert = false) {
    const ok = v.filter((x): x is number => x != null).sort((a, b) => a - b);
    // okraje 2 % pryč, ať jedna špička nezploští graf
    let lo = ok[Math.floor(ok.length * 0.02)];
    let hi = ok[Math.min(ok.length - 1, Math.ceil(ok.length * 0.98))];
    if (hi - lo < 1) [lo, hi] = [lo - 1, hi + 1];
    const pad = (hi - lo) * 0.08;
    return { lo: lo - pad, hi: hi + pad, invert };
  }

  function path(v: (number | null)[], r: { lo: number; hi: number; invert: boolean }, area = false) {
    const h = H - PAD.top - PAD.bottom;
    const py = (y: number) => {
      const t = Math.min(1, Math.max(0, (y - r.lo) / (r.hi - r.lo)));
      return PAD.top + (r.invert ? t : 1 - t) * h;
    };
    let d = '';
    let open = false;
    let first = -1;
    let lastX = 0;
    v.forEach((y, i) => {
      if (y == null) {
        open = false;
        return;
      }
      const X = px(x[i]).toFixed(1);
      d += (open ? 'L' : 'M') + X + ' ' + py(y).toFixed(1);
      if (first < 0) first = i;
      lastX = x[i];
      open = true;
    });
    if (area && first >= 0) d += `L${px(lastX).toFixed(1)} ${H - PAD.bottom}L${px(x[first]).toFixed(1)} ${H - PAD.bottom}Z`;
    return { d, py };
  }

  const charts = $derived(
    series.map((ser) => {
      const r = range(ser.values, ser.invert);
      const ok = ser.values.filter((v): v is number => v != null);
      const avg = ok.reduce((a, b) => a + b, 0) / ok.length;
      const best = ser.invert ? Math.min(...ok) : Math.max(...ok);
      return { ...ser, r, avg, best, ...path(ser.values, r, ser.area), line: ser.area ? path(ser.values, r).d : '' };
    }),
  );

  function onmove(e: PointerEvent) {
    const rect = (e.currentTarget as SVGElement).getBoundingClientRect();
    const v = ((e.clientX - rect.left - PAD.left) / plotW) * xMax;
    if (v < 0 || v > xMax) return (hover = null);
    // binární hledání nejbližšího bodu
    let lo = 0;
    let hi = x.length - 1;
    while (lo < hi) {
      const m = (lo + hi) >> 1;
      if (x[m] < v) lo = m + 1;
      else hi = m;
    }
    hover = lo > 0 && v - x[lo - 1] < x[lo] - v ? lo - 1 : lo;
  }

  // počet popisků osy podle šířky, aby se na telefonu nepřekrývaly (~56 px na popisek)
  const maxTicks = $derived(Math.max(3, Math.min(10, Math.floor(plotW / 56))));
  const ticks = $derived.by(() => {
    if (byDist) {
      const kmMax = xMax / 1000;
      const step = [0.5, 1, 2, 5, 10, 20, 50].find((s) => kmMax / s <= maxTicks) ?? 100;
      return Array.from({ length: Math.floor(kmMax / step) + 1 }, (_, i) => ({ v: i * step * 1000, l: `${num(i * step, step < 1 ? 1 : 0)} km` })).slice(1);
    }
    const step = [300, 600, 900, 1800, 3600].find((s) => xMax / s <= Math.min(8, maxTicks)) ?? 7200;
    return Array.from({ length: Math.floor(xMax / step) + 1 }, (_, i) => ({ v: i * step, l: clock(i * step) })).slice(1);
  });
  const xLabel = (i: number) => (byDist ? `${num((x[i] ?? 0) / 1000, 2)} km` : clock(x[i]));
</script>

<div class="charts" bind:clientWidth={width}>
  {#each charts as c (c.key)}
    <div class="chart">
      <div class="title">
        <span class="name"><i style:background={c.color}></i>{c.title}</span>
        <span class="vals">
          {#if hover != null && c.values[hover] != null}
            <b>{c.fmt(c.values[hover] as number)}</b> {c.unit}
          {:else}
            průměr <b>{c.fmt(c.avg)}</b> · {c.invert ? 'nejrychleji' : 'max'} <b>{c.fmt(c.best)}</b> {c.unit}
          {/if}
        </span>
      </div>
      <svg {width} height={H} role="img" aria-label="{c.title}: průměr {c.fmt(c.avg)} {c.unit}" onpointermove={onmove} onpointerleave={() => (hover = null)}>
        {#each [c.r.lo + (c.r.hi - c.r.lo) * 0.15, c.r.lo + (c.r.hi - c.r.lo) * 0.5, c.r.lo + (c.r.hi - c.r.lo) * 0.85] as g, gi (gi)}
          <line class="grid" x1={PAD.left} x2={width - PAD.right} y1={c.py(g)} y2={c.py(g)} />
          <text class="axis" x={PAD.left - 8} y={c.py(g) + 4} text-anchor="end">{c.fmt(g)}</text>
        {/each}
        {#if c.area}
          <path d={c.d} fill={c.color} opacity="0.15" />
          <path d={c.line} fill="none" stroke={c.color} stroke-width="1.5" />
        {:else}
          <path d={c.d} fill="none" stroke={c.color} stroke-width="1.5" stroke-linejoin="round" />
        {/if}
        <line class="avg" x1={PAD.left} x2={width - PAD.right} y1={c.py(c.avg)} y2={c.py(c.avg)} />
        {#if hover != null}
          <line class="cursor" x1={px(x[hover])} x2={px(x[hover])} y1={PAD.top} y2={H - PAD.bottom} />
          {#if c.values[hover] != null}
            <circle cx={px(x[hover])} cy={c.py(c.values[hover] as number)} r="4" fill={c.color} stroke="var(--surface)" stroke-width="2" />
          {/if}
        {/if}
      </svg>
    </div>
  {/each}
  <svg class="xaxis" {width} height="22" aria-hidden="true">
    {#each ticks as t (t.v)}
      <text class="axis" x={px(t.v)} y="14" text-anchor="middle" opacity={hover != null && Math.abs(px(t.v) - px(x[hover])) < 52 ? 0 : 1}>{t.l}</text>
    {/each}
    {#if hover != null}
      <text class="axis here" x={Math.min(width - 40, Math.max(PAD.left + 30, px(x[hover])))} y="14" text-anchor="middle">{xLabel(hover)}</text>
    {/if}
  </svg>
</div>

<style>
  .charts {
    display: flex;
    flex-direction: column;
    gap: 6px;
    touch-action: pan-y;
  }
  .title {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 12px;
    font-size: 0.8125rem;
    padding-left: 52px;
  }
  .name {
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .name i {
    width: 8px;
    height: 8px;
    border-radius: 50%;
  }
  .vals {
    color: var(--muted);
  }
  .vals b {
    font-family: var(--font-num);
    color: var(--text);
    font-variant-numeric: tabular-nums;
  }
  svg {
    display: block;
    cursor: crosshair;
  }
  .xaxis {
    cursor: default;
  }
  .grid {
    stroke: var(--line-soft);
  }
  .avg {
    stroke: var(--muted);
    stroke-dasharray: 3 4;
    opacity: 0.6;
  }
  .cursor {
    stroke: var(--text);
    opacity: 0.35;
  }
  .axis {
    font-size: 11px;
    fill: var(--muted);
    font-family: var(--font-num);
  }
  .axis.here {
    fill: var(--text);
    font-weight: 600;
    paint-order: stroke;
    stroke: var(--surface);
    stroke-width: 6px;
  }
</style>
