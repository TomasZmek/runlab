# Roadmapa

Architektura jádro + moduly: docs/BLUEPRINT.md (kap. 9 je pořadí přestavby).

Cíl: runlab je hlavní místo pro trénink. Přehled, progres, plán vs. skutečnost a příprava na závody.
Notion je nanejvýš doplněk. n8n zůstává jen pro čtení tabulky trenérky (Google) a posílá ji do runlabu.
Převod plánu na trénink a zápis do hodinek dělá runlab sám přes vlastní Garmin most (od v0.10.0).

## Výchozí stav (prosinec 2026, na NASu)
- Kontejner `garmin-connect:8000` (python:3.12-bookworm + vlastní `server.py` nad knihovnou garminconnect):
  čtení aktivit, zón, kalendáře; zápis, přepis, naplánování a odeslání tréninků do hodinek.
- n8n „Treninky - plan trenerky do Notion“: tabulka (jen plán, aktuální + příští týden) → Notion.
- n8n „Treninky - plan do Garmin hodinek“: Notion → GPT-4o → Garmin workout → Forerunner 970,
  hlídá duplicity, e-mail s tréninky ke kontrole.
- n8n „Garmin - rozbor behu do Notion“.

## Fáze 1: runlab jako úložiště a přehled (nic v n8n se nemění)
- ✅ Garmin most převzatý do repozitáře (`garmin/`), sdílený s n8n, vlastní sidecar zrušen.
- Import celé tabulky: nové n8n workflow jednou denně přečte všechny listy a pošle je na
  `POST /api/import/sheet` (token v hlavičce). runlab parsuje a ukládá do Parquet
  (`plan`, `profile`, `races`, `calendar`, `costs`). Formát listů: docs/sheet-format.md.
- Web: týdny a měsíce, plán vs. skutečnost po dnech, detail aktivity (mezičasy, zóny, grafy, mapa),
  zdraví a regenerace, náklady.

## Fáze 2: runlab převezme roli Notion
- V runlabu stav tréninku (naplánováno / upraveno / hotovo / vynecháno), RPE, pocity, ruční úpravy plánu.
- ✅ Převod textu plánu na trénink v runlabu (modul `plan-parser`, bez AI) s náhledem kroků (#29).
- ✅ runlab sám zapisuje tréninky do kalendáře Garminu a hodinek (#106), značka `#r` kompatibilní s n8n.
- ✅ Co je v hodinkách: kalendář Garminu v Kalendáři, stav odeslání u plánu, na přehledu co čeká na kontrolu (#137).
- n8n „tabulka trenérky do runlabu“ publikovat (#20), pak workflow „plan do Garmin hodinek“,
  „plan trenerky do Notion“ a „rozbor behu do Notion“ vypnout.

## Fáze 3: příprava na závody a progres
- Závody z kalendáře Garmin Connect (jediný zdroj, #144; list Poznámky jen volitelně `SHEET_RACES=ano`), jeden závod na den: odpočet, cílové tempo, plán objemu do závodu.
- Progres: predikce časů (Garmin + dotazník), VO2max, tempo na stejném tepu, objem, dlouhé běhy.
- Připravenost: zátěž (akutní/chronická), HRV, spánek, body battery vs. plán.
- Omezení z kalendáře (dovolené, služebky) přímo v plánu.

## Později / k rozhodnutí
- Editor kroků tréninku a LLM jako záloha pro zápisy, kterým parser nerozumí (#30).
- ✅ Odhad délky a času volného běhu z tempa lehkých běhů (#33): km a minuty u tréninku, plánované km za týden v kalendáři.
- CI: `cargo test` a `clippy` na každý push.
