# Roadmapa

Cíl: runlab je hlavní místo pro trénink. Přehled, progres, plán vs. skutečnost a příprava na závody.
Notion je nanejvýš doplněk. n8n zůstává pro integrace (Google, OpenAI, Gmail) a zápis do hodinek,
dokud se to nevyplatí přesunout.

## Výchozí stav (prosinec 2026, na NASu)
- Kontejner `garmin-connect:8000` (python:3.12-bookworm + vlastní `server.py` nad knihovnou garminconnect):
  čtení aktivit, zón, kalendáře; zápis, přepis, naplánování a odeslání tréninků do hodinek.
- n8n „Treninky - plan trenerky do Notion“: tabulka (jen plán, aktuální + příští týden) → Notion.
- n8n „Treninky - plan do Garmin hodinek“: Notion → GPT-4o → Garmin workout → Forerunner 970,
  hlídá duplicity, e-mail s tréninky ke kontrole.
- n8n „Garmin - rozbor behu do Notion“.

## Fáze 1: runlab jako úložiště a přehled (nic v n8n se nemění)
- Garmin data přes existující `garmin-connect` místo vlastního sidecaru (jedno přihlášení).
  Chybějící endpointy (zdraví, detaily aktivit) doplnit do `server.py`. Vlastní sidecar zrušit.
- Import celé tabulky: nové n8n workflow jednou denně přečte všechny listy a pošle je na
  `POST /api/import/sheet` (token v hlavičce). runlab parsuje a ukládá do Parquet
  (`plan`, `profile`, `races`, `calendar`, `costs`). Formát listů: docs/sheet-format.md.
- Web: týdny a měsíce, plán vs. skutečnost po dnech, detail aktivity (mezičasy, zóny, grafy, mapa),
  zdraví a regenerace, náklady.

## Fáze 2: runlab převezme roli Notion
- V runlabu stav tréninku (naplánováno / upraveno / hotovo / vynecháno), RPE, pocity, ruční úpravy plánu.
- runlab nabídne `GET /api/plan?from&to` ve tvaru, který dnes n8n čte z Notion.
  Workflow „plan do Garmin hodinek“ přepnout z Notion na runlab (jen vstupní uzel).
- Zobrazit, co je v hodinkách: kalendář Garminu, co n8n poslalo, co čeká na kontrolu.
- Workflow „plan trenerky do Notion“ a „rozbor behu do Notion“ vypnout, nebo nechat Notion jako zrcadlo.

## Fáze 3: příprava na závody a progres
- Závody z listu Poznámky (datum, cílový čas): odpočet, cílové tempo, plán objemu do závodu.
- Progres: predikce časů (Garmin + dotazník), VO2max, tempo na stejném tepu, objem, dlouhé běhy.
- Připravenost: zátěž (akutní/chronická), HRV, spánek, body battery vs. plán.
- Omezení z kalendáře (dovolené, služebky) přímo v plánu.

## Později / k rozhodnutí
- Převod textu plánu na trénink (dnes GPT-4o v n8n) přesunout do runlabu, s náhledem a editorem kroků.
- Deterministický parser běžných zápisů jako levnější první krok, LLM jako záloha.
- Odhad délky volného běhu.
- CI: `cargo test` a `clippy` na každý push.
