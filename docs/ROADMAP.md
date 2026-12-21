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

## 3. Google tabulka od trenérky
- Formát všech listů je popsaný v docs/sheet-format.md.
- Tabulka je soukromá a trenérčina, takže nejde publikovat jako CSV. Čtení přes Google Sheets API
  v sidecaru (jen čtení), token uložený ve volume stejně jako u Garminu.
- Synchronizace do `plan.parquet` (den → text plánu, skutečnost, km, RPE), `races.parquet` a
  `calendar.parquet` (závody s cílovým časem, dovolené, služebky), `profile` (tréninková tempa, PB, cíle),
  `costs.parquet` (platby, výživa).
- V přehledu: plán vs. skutečnost po týdnech, odpočet do závodů, náklady za měsíc a rok.

## 4. LLM převod textu na trénink
- Slovní popis z tabulky → strukturovaný trénink (bod 2) přes LLM s vynuceným JSON schématem.
  V promptu slovníček zkratek a tréninková tempa z dotazníku (pro „tempo“, „T10“ apod.).
  Osobní a zdravotní údaje z dotazníku se do LLM neposílají.
- Poskytovatel přepínatelný (OpenAI, Anthropic, lokální model); klíč jen v env.
- Výsledek se vždy validuje v Rustu a ukáže k potvrzení, než se nahraje do Garminu.
- Běžné zápisy půjde parsovat i bez LLM (levnější, deterministické); LLM jako záloha.

## 5. Další
- Odhad délky volného běhu (z tempa a tepu podobných běhů).
- Ověřit parsování zdravotních dat na skutečných odpovědích Garminu (uložit vzorky do testů).
- CI: `cargo test` a `clippy` na každý push, ne jen Docker build na main.
