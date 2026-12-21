# Roadmapa

Cíl: lepší přehled o běžeckém tréninku a pohodlná cesta „plán v tabulce → trénink v hodinkách“.

## 1. Detail aktivity
- `GET /activities/{id}`: souhrn, mezičasy po km/kolech, čas v tepových zónách.
- Graf tempa, tepu a výšky z `details` (časová řada), mapa trasy (Leaflet + OSM dlaždice).
- Detail se stahuje líně při prvním otevření a cachuje do `data/details/{id}.parquet`.

## 2. Vlastní formát tréninku a zápis do hodinek
- Vlastní jednoduchý model tréninku v Rustu (kroky: rozklus / úsek / pauza / výklus / opakování;
  délka čas nebo vzdálenost; cíl tempo nebo tepová zóna).
- Převod modelu na Garmin workout JSON, nahrání přes sidecar `POST /workouts`
  a naplánování na datum (`/workouts/{id}/schedule`), odkud si ho hodinky stáhnou.
- Webový editor a náhled tréninku (délka, odhad času a km).

## 3. Plán z Google tabulky
- Zdroj: Google Sheet, řádek = datum + slovní popis tréninku (např. „15' rozklus, 6×1 km @4:05 p. 2' klus, 10' výklus“).
- Načtení: nejjednodušeji CSV export publikované tabulky (bez přihlášení), případně Sheets API se service accountem.
- Synchronizace plánu do `plan.parquet`, v přehledu plán vs. skutečnost po týdnech.

## 4. LLM převod textu na trénink
- Slovní popis z tabulky → strukturovaný trénink (bod 2) přes LLM s vynuceným JSON schématem.
- Poskytovatel přepínatelný (OpenAI, Anthropic, lokální model); klíč jen v env.
- Výsledek se vždy validuje v Rustu a ukáže k potvrzení, než se nahraje do Garminu.
- Běžné zápisy půjde parsovat i bez LLM (levnější, deterministické); LLM jako záloha.

## 5. Další
- Odhad délky volného běhu (z tempa a tepu podobných běhů).
- Ověřit parsování zdravotních dat na skutečných odpovědích Garminu (uložit vzorky do testů).
- CI: `cargo test` a `clippy` na každý push, ne jen Docker build na main.
