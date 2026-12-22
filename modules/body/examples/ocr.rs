//! Ruční zkouška OCR: `cargo run -p runlab-mod-body --example ocr -- protokol.jpg`
fn main() {
    let path = std::env::args().nth(1).expect("cesta k obrázku");
    let bytes = std::fs::read(path).expect("čtení souboru");
    match runlab_mod_body::ocr::recognize(&bytes) {
        Ok(r) => println!("{}", serde_json::to_string_pretty(&r).unwrap()),
        Err(e) => eprintln!("chyba: {e:#}"),
    }
}
