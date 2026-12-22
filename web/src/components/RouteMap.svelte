<script lang="ts">
  import L from 'leaflet';
  import 'leaflet/dist/leaflet.css';
  import type { MapInfo } from '../lib/types';

  let {
    lat,
    lon,
    info,
    hover = null,
  }: { lat: (number | null)[]; lon: (number | null)[]; info: MapInfo; hover?: number | null } = $props();

  let el: HTMLDivElement;
  let map: L.Map | undefined;
  let marker: L.CircleMarker | undefined;

  const ok = (a: number | null, b: number | null): a is number => a != null && b != null && !(a === 0 && b === 0);

  $effect(() => {
    const pts: L.LatLngTuple[] = [];
    lat.forEach((a, i) => ok(a, lon[i]) && pts.push([a, lon[i] as number]));
    if (pts.length < 2) return;
    const css = getComputedStyle(document.documentElement);
    const accent = css.getPropertyValue('--accent').trim() || '#ea580c';
    map = L.map(el, { scrollWheelZoom: false, attributionControl: true, zoomSnap: 0.25 });
    L.tileLayer(info.tiles, { maxZoom: info.max_zoom, attribution: info.attribution }).addTo(map);
    // podklad pod čarou, ať je vidět na každé mapě
    L.polyline(pts, { color: '#fff', weight: 7, opacity: 0.9 }).addTo(map);
    const line = L.polyline(pts, { color: accent, weight: 4 }).addTo(map);
    L.circleMarker(pts[0], { radius: 7, color: '#fff', weight: 2, fillColor: '#15803d', fillOpacity: 1 }).bindTooltip('Start').addTo(map);
    L.circleMarker(pts[pts.length - 1], { radius: 7, color: '#fff', weight: 2, fillColor: '#0f172a', fillOpacity: 1 }).bindTooltip('Cíl').addTo(map);
    map.fitBounds(line.getBounds(), { padding: [24, 24] });
    // kolečko myši zoomuje až po kliknutí do mapy, stránka se jinak neposouvá
    map.once('focus', () => map?.scrollWheelZoom.enable());
    const ro = new ResizeObserver(() => map?.invalidateSize());
    ro.observe(el);
    return () => {
      ro.disconnect();
      map?.remove();
      map = marker = undefined;
    };
  });

  // bod pod kurzorem z grafů
  $effect(() => {
    if (!map) return;
    const i = hover;
    if (i == null || !ok(lat[i], lon[i])) {
      marker?.remove();
      marker = undefined;
      return;
    }
    const p: L.LatLngTuple = [lat[i] as number, lon[i] as number];
    if (marker) marker.setLatLng(p);
    else marker = L.circleMarker(p, { radius: 8, color: '#fff', weight: 3, fillColor: '#1d4ed8', fillOpacity: 1, interactive: false }).addTo(map);
  });
</script>

<div class="map" bind:this={el} role="region" aria-label="Mapa trasy"></div>

<style>
  .map {
    height: 100%;
    min-height: 320px;
    border-radius: var(--radius-sm);
    overflow: hidden;
    background: var(--line-soft);
    z-index: 0;
  }
  :global(:root[data-theme='dark']) .map :global(.leaflet-tile-pane) {
    filter: brightness(0.75) contrast(1.1) saturate(0.6);
  }
</style>
