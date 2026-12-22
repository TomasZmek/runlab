// Mapa trasy v detailu aktivity (modul activity-map). Data: data-trasa = [[lat, lon], …].
(function () {
  var el = document.getElementById('rl-mapa');
  if (!el || !window.L) return;
  var pts = JSON.parse(el.getAttribute('data-trasa'));
  var m = L.map(el, { scrollWheelZoom: false });
  L.tileLayer(el.getAttribute('data-dlazdice') + '/{z}/{x}/{y}', {
    maxZoom: 19,
    attribution: '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors'
  }).addTo(m);
  var line = L.polyline(pts, { color: '#2a6', weight: 4 }).addTo(m);
  L.circleMarker(pts[0], { radius: 6, color: '#2a6', fillOpacity: 1 }).addTo(m).bindTooltip('start');
  L.circleMarker(pts[pts.length - 1], { radius: 6, color: '#c33', fillOpacity: 1 }).addTo(m).bindTooltip('cíl');
  m.fitBounds(line.getBounds(), { padding: [20, 20] });
})();
