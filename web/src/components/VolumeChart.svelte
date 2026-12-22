<script lang="ts">
  import type { WeekVolume } from '../lib/types';
  import { num, dayMonth, duration } from '../lib/format';

  let { weeks }: { weeks: WeekVolume[] } = $props();

  const periods = [
    { n: 8, label: '8 týdnů' },
    { n: 16, label: '16 týdnů' },
    { n: 52, label: 'Rok' },
  ];
  let n = $state(16);
  let width = $state(600);
  let hover = $state<number | null>(null);

  const H = 200;
  const PAD = { top: 18, bottom: 26, left: 44, right: 0 };

  const data = $derived(weeks.slice(-n));
  const max = $derived(Math.max(10, ...data.map((w) => w.km)));
  // „hezký“ krok mřížky: 10, 20, 25, 50 km…
  const step = $derived([5, 10, 20, 25, 50, 100].find((s) => max / s <= 4) ?? 100);
  const top = $derived(Math.ceil(max / step) * step);
  const grid = $derived(Array.from({ length: Math.round(top / step) + 1 }, (_, i) => i * step));
  const plotH = H - PAD.top - PAD.bottom;
  const slot = $derived((width - PAD.left) / Math.max(1, data.length));
  const bx = (i: number) => PAD.left + i * slot;
  const barW = $derived(Math.max(3, Math.min(36, slot * 0.62)));
  const y = (v: number) => PAD.top + plotH - (v / top) * plotH;
  // průměr bez rozběhnutého aktuálního týdne
  const done = $derived(data.slice(0, -1));
  const avg = $derived(done.length ? done.reduce((a, w) => a + w.km, 0) / done.length : 0);
  // popisky osy x: u dlouhého období jen každý n-tý
  const every = $derived(Math.ceil(data.length / Math.max(1, Math.floor((width - PAD.left) / 64))));
  const tip = $derived(hover == null ? null : data[hover]);

  function label(w: WeekVolume) {
    const d = new Date(w.start + 'T12:00:00');
    return `${d.getDate()}. ${d.getMonth() + 1}.`;
  }

</script>

<div class="head">
  <h2>Kilometry po týdnech</h2>
  <div class="seg" role="group" aria-label="Období">
    {#each periods as p (p.n)}
      <button aria-pressed={n === p.n} onclick={() => ((n = p.n), (hover = null))}>{p.label}</button>
    {/each}
  </div>
</div>

<div class="plot" bind:clientWidth={width}>
  <svg
    {width}
    height={H}
    role="img"
    aria-label={`Kilometry po týdnech, ${data.length} týdnů, průměr ${num(avg, 1)} km`}
  >
    {#each grid as g (g)}
      <line x1={PAD.left} x2={width} y1={y(g)} y2={y(g)} class="grid" />
      <text x={PAD.left - 8} y={y(g) + 4} class="axis" text-anchor="end">{g} km</text>
    {/each}
    {#if avg > 0}
      <line x1={PAD.left} x2={width} y1={y(avg)} y2={y(avg)} class="avg" />
    {/if}
    {#each data as w, i (w.week)}
      <rect
        role="presentation"
        x={bx(i)}
        y={PAD.top}
        width={slot}
        height={plotH}
        fill="transparent"
        onmouseenter={() => (hover = i)}
        onmouseleave={() => (hover = null)}
      />
      <rect
        x={bx(i) + (slot - barW) / 2}
        y={y(w.km)}
        width={barW}
        height={Math.max(0, PAD.top + plotH - y(w.km))}
        rx={Math.min(6, barW / 3)}
        class={['bar', { current: i === data.length - 1, active: hover === i }]}
        pointer-events="none"
      />
      {#if i % every === (data.length - 1) % every}
        <text x={bx(i) + slot / 2} y={H - 8} class="axis" text-anchor="middle">{label(w)}</text>
      {/if}
    {/each}
  </svg>
  {#if tip && hover != null}
    <div class="tip" style:left={`${Math.min(Math.max(bx(hover) + slot / 2, 80), width - 80)}px`}>
      <b>Týden od {dayMonth(tip.start)}</b>
      <span class="num">{num(tip.km, 1)} km · {tip.runs} {tip.runs === 1 ? 'běh' : tip.runs >= 2 && tip.runs <= 4 ? 'běhy' : 'běhů'}</span>
      <span class="muted">{duration(tip.hours * 3600)}{hover === data.length - 1 ? ' · rozběhnutý týden' : ''}</span>
    </div>
  {/if}
</div>

<table class="sr-only">
  <caption>Kilometry po týdnech</caption>
  <thead><tr><th>Týden od</th><th>km</th><th>běhy</th></tr></thead>
  <tbody>
    {#each data as w (w.week)}<tr><td>{dayMonth(w.start)}</td><td>{num(w.km, 1)}</td><td>{w.runs}</td></tr>{/each}
  </tbody>
</table>

<div class="legend">
  <span><i class="sw"></i>uběhnuto</span>
  <span><i class="sw cur"></i>tento týden</span>
  <span><i class="sw avgl"></i>průměr <b class="num">{num(avg, 1)} km</b></span>
</div>

<style>
  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  .seg {
    display: flex;
    background: var(--line-soft);
    border-radius: 10px;
    padding: 3px;
  }
  .seg button {
    border: 0;
    background: transparent;
    color: var(--text-2);
    font-size: 13px;
    padding: 6px 12px;
    min-height: 32px;
    border-radius: 8px;
    cursor: pointer;
  }
  .seg button[aria-pressed='true'] {
    background: var(--surface);
    color: var(--text);
    font-weight: 600;
    box-shadow: 0 1px 2px rgb(0 0 0 / 0.08);
  }
  .plot {
    position: relative;
  }
  svg {
    display: block;
    overflow: visible;
  }
  svg:focus-visible {
    outline-offset: 4px;
  }
  .grid {
    stroke: var(--line-soft);
  }
  .avg {
    stroke: var(--muted);
    stroke-dasharray: 4 4;
  }
  .axis {
    font-size: 11px;
    fill: var(--muted);
    font-family: var(--font-num);
  }
  .bar {
    fill: var(--accent);
    transition: opacity 0.15s;
  }
  .bar.current {
    fill: var(--accent-faint);
  }
  .plot:hover .bar:not(.active) {
    opacity: 0.55;
  }
  .tip {
    position: absolute;
    top: -6px;
    transform: translate(-50%, -100%);
    background: var(--text);
    color: var(--surface);
    padding: 8px 12px;
    border-radius: 10px;
    font-size: 13px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    white-space: nowrap;
    pointer-events: none;
    z-index: 2;
  }
  .tip .muted {
    color: var(--line);
  }
  .legend {
    display: flex;
    gap: 18px;
    flex-wrap: wrap;
    font-size: 13px;
    color: var(--text-2);
    margin-top: 10px;
  }
  .legend span {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .sw {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    background: var(--accent);
  }
  .sw.cur {
    background: var(--accent-faint);
  }
  .sw.avgl {
    height: 0;
    border-top: 2px dashed var(--muted);
    border-radius: 0;
  }
</style>
