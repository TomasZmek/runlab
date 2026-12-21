# Moduly

Každý modul je samostatný crate `modules/<id>`, závisí jen na `runlab-core`, nikdy na jiném modulu.
Pravidla a manifest: docs/BLUEPRINT.md kap. 4 a 7.

Nový modul: crate `modules/<id>` s názvem `runlab-mod-<id>`, v `crates/runlab-app/Cargo.toml`
volitelná závislost a feature `mod-<id>`, registrace ve funkci `modules()` v `crates/runlab-app/src/main.rs`.
Testy modulu běží proti jádru s falešnou externí službou (vzor: `modules/garmin-bridge`).
