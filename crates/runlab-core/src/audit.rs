//! Audit (docs/BLUEPRINT.md kap. 6.4): kdo, kdy, odkud a co změnil.
//!
//! Append-only JSON Lines v `data/auth/audit.jsonl` (vedle účtů, práva jen pro vlastníka); soubor se
//! nepřepisuje, takže zápis nemůže poškodit starší záznamy. Nad 5 MB se odsune do `audit.1.jsonl`.
//! Hesla, tokeny ani obsah dat se nezapisují, jen akce a stručný popis (jméno účtu, id modulu…).
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const ROTATE_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEntry {
    pub ts: i64,
    pub user: String,
    pub ip: String,
    pub action: String,
    pub detail: String,
}

#[derive(Debug)]
pub struct AuditLog {
    path: PathBuf,
    lock: Mutex<()>,
}

impl AuditLog {
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(AuditLog { path, lock: Mutex::new(()) })
    }

    pub fn write(&self, user: &str, ip: &str, action: &str, detail: &str) {
        let e = AuditEntry { ts: chrono::Utc::now().timestamp(), user: user.into(), ip: ip.into(), action: action.into(), detail: detail.into() };
        let _g = self.lock.lock().unwrap();
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > ROTATE_BYTES) {
            let _ = std::fs::rename(&self.path, self.path.with_extension("1.jsonl"));
        }
        let res = (|| -> std::io::Result<()> {
            let mut opts = std::fs::OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&self.path)?;
            writeln!(f, "{}", serde_json::to_string(&e).unwrap_or_default())
        })();
        if let Err(err) = res {
            eprintln!("audit: zápis selhal: {err}");
        }
    }

    /// Posledních `limit` záznamů, nejnovější první.
    pub fn recent(&self, limit: usize) -> Vec<AuditEntry> {
        let raw = std::fs::read_to_string(&self.path).unwrap_or_default();
        raw.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(limit).collect()
    }
}

/// Zapíše akci aktuálního uživatele (v požadavku za `auth::protect`; jinde nedělá nic).
pub fn audit(action: &str, detail: &str) {
    if let Some(u) = crate::auth::current() {
        if let Some(log) = &u.audit {
            log.write(&u.actor(), &u.ip, action, detail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;

    #[test]
    fn zapis_a_cteni() {
        let dir = TempDir::new("audit");
        let log = AuditLog::new(dir.0.join("audit.jsonl"));
        log.write("tomas", "1.1.1.1", "prihlaseni", "");
        log.write("tomas", "1.1.1.1", "modul-zapnut", "garmin-bridge");
        let r = log.recent(10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].action, "modul-zapnut");
        assert_eq!(log.recent(1).len(), 1);
    }
}
