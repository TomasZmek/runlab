# runlab – poznámky pro vývoj

Osobní self-hosted „lehká Strava“ nad daty z Garmin Connect. Jeden uživatel, běží na domácím NAS
(amd64 i arm64). Popis architektury je v README.md, plán v docs/ROADMAP.md.

## Pravidla
- UI, komentáře a commity česky.
- Žádná hesla, tokeny ani API klíče v kódu, obrazech ani v gitu. Tajné hodnoty jen přes env / volume.
- Sidecar (Python) zůstává tenký: jen volá `garminconnect` a vrací JSON. Logika, úložiště a web patří do Rust jádra.
- Úložiště je Parquet (jeden soubor na tabulku, atomický zápis přes `store::upsert`). Žádná SQL DB.
- Odpovědi Garminu nejsou garantované, parsovat defenzivně (`Option`, `pointer`), chybějící = null.
- Verze `garminconnect` je v sidecar/Dockerfile zafixovaná; při povýšení zkontrolovat signatury metod.

## Lokální vývoj bez Garminu
```
pip install fastapi uvicorn
(cd dev && uvicorn mock_sidecar:app --port 8001) &
cd core && RUNLAB_DATA=/tmp/runlab SIDECAR_URL=http://127.0.0.1:8001 BIND=127.0.0.1:8080 SYNC_FROM=2025-06-01 cargo run
```
Mock vrací vymyšlené aktivity a zdraví. Nové endpointy sidecaru doplňovat i do mocku.

## Kontroly
`cd core && cargo build && cargo test && cargo clippy` (první build kvůli Polars ~2 min).
