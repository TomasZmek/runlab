# runlab

Rychlý osobní web nad Garmin daty. Garmin Connect slouží jen jako zdroj dat a cesta k hodinkám.

- `sidecar/` – Python, tenká vrstva nad `garminconnect`, jen předává JSON
- `core/` – Rust (axum + Polars), ukládá do Parquet souborů, renderuje stránky na serveru (bez JS)
- data: `data/parquet/activities.parquet`, `data/parquet/wellness.parquet`; tokeny: `data/tokens`

## Spuštění na Synology

1. `mkdir -p data/tokens data/parquet`
2. Jednorázové přihlášení, **zadáváš ty sám** (heslo ani MFA kód se nikam neukládají, uloží se jen token):
   `docker compose run --rm -it sidecar python login.py`
3. `docker compose up -d --build` (první build Rustu s Polars na NASu trvá dlouho)
4. Web: `http://nas:8080`. Synchronizace běží při startu a pak každých 30 minut, ručně tlačítkem.

## Stav

Hotovo: sync aktivit a zdraví, přehled týdnů a měsíců, seznam aktivit, `/api/volume?period=week|month`.
Nehotovo: detail aktivity (splity, tep, zóny, mapa), převod plánu z tabulky do hodinek, odhad délky volného běhu.
Parsování zdravotních dat (HRV, klidový tep, spánek, body battery, připravenost) je psané podle dokumentace
a zatím neověřené na skutečných odpovědích Garminu, ověř po prvním syncu, jestli tabulka není prázdná.
