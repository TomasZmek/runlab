# runlab – poznámky pro vývoj

Osobní self-hosted „lehká Strava“ nad daty z Garmin Connect. Jeden uživatel, běží na domácím NAS
(amd64 i arm64). Cílová architektura (jádro + moduly) je v docs/BLUEPRINT.md, plán v docs/ROADMAP.md.

## Pravidla
- UI, komentáře a commity česky.
- Nové obrazovky patří do webové aplikace `web/` nad JSON API (`/api/v1/…`), ne do HTML skládaného v Rustu (#75).
- Žádná hesla, tokeny ani API klíče v kódu, obrazech ani v gitu. Tajné hodnoty jen přes env / volume.
- Garmin most (`services/garmin-bridge/server.py`) zůstává tenký: jen volá `garminconnect` a vrací JSON. Logika, úložiště a web patří do Rust jádra.
- Most sdílí n8n na NASu (workflow plánu do hodinek). Stávající endpointy, jejich parametry, chybové kódy a tvar `{data}` neměnit; přidávat jen nové. Hlídají to `services/garmin-bridge/test_server.py`.
- Žádné druhé přihlášení ke Garminu: vše jde přes most.
- Úložiště je Parquet (jeden soubor na tabulku, atomický zápis přes `store::upsert`). Žádná SQL DB.
- Odpovědi Garminu nejsou garantované, parsovat defenzivně (`Option`, `pointer`), chybějící = null.
- Verze `garminconnect` je v services/garmin-bridge/Dockerfile zafixovaná; při povýšení zkontrolovat, že existují všechny metody, které most volá.

## Lokální vývoj bez Garminu
```
pip install fastapi uvicorn
(cd dev && uvicorn mock_garmin:app --port 8000) &
RUNLAB_DATA=/tmp/runlab GARMIN_URL=http://127.0.0.1:8000 GARMIN_API_KEY=$(printf 'k%.0s' {1..40}) BIND=127.0.0.1:8080 SYNC_FROM=2025-06-01 cargo run -p runlab-app
```
Mock vrací vymyšlené aktivity a zdraví. Nové endpointy mostu doplňovat i do mocku.
Webová aplikace: `(cd web && npm ci && npm run build)` před `cargo run` (servíruje se z `web/dist` pod `/app`),
nebo `npm run dev` ve `web/` proti běžícímu runlabu.

## Práce a evidence
- Každá práce má issue na GitHubu (milníky = kroky z docs/BLUEPRINT.md kap. 9). Nová práce = nejdřív issue.
- Commity odkazují issue (`#12`).

## Větve
- `main` = jen verze k vydání (merge z `develop`; verze z `Cargo.toml` + `docs/releases/vX.Y.Z.md`, workflow
  `docker.yml` po merge sám vytvoří tag, GitHub Release a obrazy na ghcr.io; nasazení `deploy/`).
- `develop` = vývojová větev, sem se merguje hotová práce.
- Každý ticket má vlastní větev z `develop`: `feature/<číslo>-<krátký-popis>` (např. `feature/6-workspace`),
  oprava `fix/<číslo>-…`.
- Hotový ticket: PR do `develop` s `Closes #<číslo>`, po zelených testech merge, issue se uzavře
  a větev ticketu se smaže.
- Nic se necommituje přímo do `main`; do `develop` přímo jen drobnosti bez ticketu (překlepy v dokumentaci).
- Repozitář je **veřejný**: do issues, commitů a dokumentace nepatří osobní údaje, ID tabulky,
  zdravotní data, platby ani skutečná tréninková data (testy jen se syntetickými daty).

## Repozitář
Git repozitář je ve formátu SHA-256. `actions/checkout` ho neumí, workflow proto stahují kód ručně (`git init --object-format=sha256`).

## Kontroly
`cd services/garmin-bridge && python -m unittest -v`, `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings` (první build kvůli Polars ~2 min).
Web: `cd web && npm run check && npm run build`.
Pravidla modulů (BLUEPRINT kap. 7.4): `cargo clippy -p runlab-app --no-default-features --all-targets -- -D warnings` (aplikace bez modulů) a `scripts/check-modules.sh` (jádro ani modul nezávisí na jiném modulu).

## Struktura
`crates/runlab-core` jádro (nezná moduly) · `crates/runlab-app` binárka · `modules/<id>` moduly · `services/garmin-bridge` Python most · `web/` webová aplikace (Svelte 5 + Vite + TS) nad `/api/v1` · `dev/` mock pro lokální vývoj.
