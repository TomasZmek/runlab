//! TOTP (RFC 6238: HMAC-SHA1, 6 číslic, krok 30 s) pro druhý faktor přihlášení.
//! Funguje s běžnými aplikacemi (Google Authenticator, Aegis, 1Password, Bitwarden…).
use hmac::{Hmac, Mac};
use qrcode::{render::svg, QrCode};
use rand::{rngs::OsRng, RngCore};
use sha1::Sha1;

const STEP: u64 = 30;
const DIGITS: u32 = 6;
const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Nové tajemství (160 bitů) v base32, jak ho chtějí aplikace.
pub fn generate_secret() -> String {
    let mut b = [0u8; 20];
    OsRng.fill_bytes(&mut b);
    base32_encode(&b)
}

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let v = B32.iter().position(|&x| x as char == c.to_ascii_uppercase())? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

fn code_at(secret: &[u8], step: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC bere klíč libovolné délky");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[19] & 0xf) as usize;
    let bin = u32::from_be_bytes([h[off] & 0x7f, h[off + 1], h[off + 2], h[off + 3]]);
    bin % 10u32.pow(DIGITS)
}

/// Ověří kód (tolerance ±1 krok kvůli posunu hodin). Vrátí použitý krok; kód z kroku `<= last`
/// odmítne, aby nešel použít dvakrát.
pub fn verify(secret_b32: &str, code: &str, now_secs: i64, last: u64) -> Option<u64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != DIGITS as usize || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let want: u32 = code.parse().ok()?;
    let secret = base32_decode(secret_b32)?;
    let cur = (now_secs.max(0) as u64) / STEP;
    [cur.saturating_sub(1), cur, cur + 1].into_iter().find(|&s| s > last && code_at(&secret, s) == want)
}

/// Aktuální kód (pro testy).
pub fn code_for(secret_b32: &str, now_secs: i64) -> Option<String> {
    Some(format!("{:06}", code_at(&base32_decode(secret_b32)?, now_secs.max(0) as u64 / STEP)))
}

/// Adresa pro aplikaci (QR kód).
pub fn otpauth_uri(issuer: &str, account: &str, secret_b32: &str) -> String {
    let enc = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20");
    format!("otpauth://totp/{}:{}?secret={secret_b32}&issuer={}&digits={DIGITS}&period={STEP}", enc(issuer), enc(account), enc(issuer))
}

/// QR kód jako inline SVG (bez JavaScriptu a externích služeb).
pub fn qr_svg(data: &str) -> String {
    QrCode::new(data.as_bytes())
        .map(|c| c.render::<svg::Color>().min_dimensions(200, 200).quiet_zone(true).build())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_tam_a_zpet() {
        assert_eq!(base32_encode(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32_decode("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap(), b"12345678901234567890");
        assert!(base32_decode("1!").is_none());
    }

    #[test]
    fn testovaci_vektory_rfc6238() {
        let s = b"12345678901234567890";
        // RFC 6238 příloha B (SHA-1), posledních 6 z 8 číslic
        assert_eq!(code_at(s, 59 / 30), 287082);
        assert_eq!(code_at(s, 1111111109 / 30), 81804);
        assert_eq!(code_at(s, 2000000000 / 30), 279037);
    }

    #[test]
    fn overeni_s_tolerancí_a_bez_opakovani() {
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(verify(secret, "081804", 1111111109, 0), Some(1111111109 / 30));
        assert_eq!(verify(secret, "081 804", 1111111109 + 30, 0), Some(1111111109 / 30), "o krok později ještě platí");
        assert_eq!(verify(secret, "081804", 1111111109 + 90, 0), None, "starý kód");
        assert_eq!(verify(secret, "081804", 1111111109, 1111111109 / 30), None, "už použitý krok");
        assert_eq!(verify(secret, "08180", 1111111109, 0), None);
        assert_eq!(verify(secret, "abcdef", 1111111109, 0), None);
    }

    #[test]
    fn uri_a_qr() {
        let u = otpauth_uri("runlab", "tomas", "ABC");
        assert_eq!(u, "otpauth://totp/runlab:tomas?secret=ABC&issuer=runlab&digits=6&period=30");
        assert!(qr_svg(&u).contains("<svg"));
        assert_eq!(generate_secret().len(), 32);
    }
}
