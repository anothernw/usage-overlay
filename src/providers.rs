//! Pengambil data kuota. Semua lewat klien resmi masing-masing agent, jadi
//! aplikasi ini tidak pernah membaca atau mengirim token login.

use crate::config::{self, Config};
use crate::time::Local;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Claude,
    Codex,
    Gemini,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reset {
    At(Local),
    Text(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub label: String,
    pub remaining: f32,
    pub reset: Reset,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Claude, Kind::Codex, Kind::Gemini];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Claude => "Claude",
            Kind::Codex => "Codex",
            Kind::Gemini => "Gemini",
        }
    }

    pub fn locate(self, cfg: &Config) -> Option<PathBuf> {
        let (custom, exe) = match self {
            Kind::Claude => (&cfg.claude_path, "claude.exe"),
            Kind::Codex => (&cfg.codex_path, "codex.exe"),
            Kind::Gemini => (&cfg.gemini_path, "agy.exe"),
        };
        if let Some(p) = custom {
            return p.is_file().then(|| p.clone());
        }
        let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        let roaming = PathBuf::from(std::env::var_os("APPDATA")?);
        let vscode = home.join(".vscode/extensions");
        on_path(exe).or_else(|| match self {
            Kind::Claude => [
                home.join(".local/bin/claude.exe"),
                roaming.join("npm/node_modules/@anthropic-ai/claude-code/bin/claude.exe"),
            ]
            .into_iter()
            .find(|p| p.is_file())
            .or_else(|| {
                newest(
                    &vscode,
                    "anthropic.claude-code-",
                    "resources/native-binary/claude.exe",
                )
            }),
            Kind::Codex => newest(&local.join("OpenAI/Codex/bin"), "", exe)
                .or_else(|| newest(&vscode, "openai.chatgpt-", "bin/windows-x86_64/codex.exe")),
            Kind::Gemini => [
                local.join("agy/bin/agy.exe"),
                // Dipasang otomatis oleh ekstensi VS Code Antigravity.
                home.join(".gemini/bin/agy.exe"),
                home.join(".local/bin/agy.exe"),
            ]
            .into_iter()
            .find(|p| p.is_file()),
        })
    }

    pub fn fetch(self, exe: &Path) -> Result<Vec<Limit>, String> {
        let limits = match self {
            Kind::Claude => fetch_claude(exe),
            Kind::Codex => fetch_codex(exe),
            Kind::Gemini => run(command(exe).arg("usage")).map(|text| parse_gemini(&text)),
        }?;
        if limits.is_empty() {
            return Err("tidak ada data limit".into());
        }
        Ok(limits)
    }
}

fn on_path(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(exe))
        .find(|p| p.is_file())
}

/// Cari `dir/<prefix>*/<tail>` dengan executable yang paling baru.
fn newest(dir: &Path, prefix: &str, tail: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path().join(tail))
        .filter_map(|p| {
            Some((
                p.metadata()
                    .ok()?
                    .modified()
                    .unwrap_or(SystemTime::UNIX_EPOCH),
                p,
            ))
        })
        .max()
        .map(|(_, p)| p)
}

fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.current_dir(config::dir())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    c
}

/// Mematikan proses anak pada semua jalur keluar.
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(c: &mut Command) -> Result<Guard, String> {
    c.spawn().map(Guard).map_err(|_| "gagal dijalankan".into())
}

fn run(c: &mut Command) -> Result<String, String> {
    let mut child = spawn(c)?;
    let mut out = child.0.stdout.take().ok_or("stdout tidak tersedia")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    let bytes = rx.recv_timeout(TIMEOUT).map_err(|_| "waktu habis")?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Diset bila `/usage` ternyata diperlakukan sebagai prompt biasa oleh versi
/// CLI yang terpasang. Setelah itu Claude tidak dipanggil lagi, supaya
/// pemantau kuota tidak justru menghabiskan kuota.
static CLAUDE_UNSAFE: AtomicBool = AtomicBool::new(false);

fn fetch_claude(exe: &Path) -> Result<Vec<Limit>, String> {
    if CLAUDE_UNSAFE.load(Ordering::Relaxed) {
        return Err("perbarui Claude Code".into());
    }
    let text = run(command(exe).args([
        "-p",
        "/usage",
        "--output-format",
        "json",
        "--model",
        "haiku",
        "--max-budget-usd",
        "0.01",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--setting-sources",
        "project",
    ]))?;
    let v: Value = serde_json::from_str(text.trim()).map_err(|_| "respons tidak dikenali")?;
    if used_model(&v) {
        CLAUDE_UNSAFE.store(true, Ordering::Relaxed);
        return Err("perbarui Claude Code".into());
    }
    if v["is_error"] == true {
        return Err("Claude Code melaporkan error".into());
    }
    Ok(parse_claude(v["result"].as_str().unwrap_or("")))
}

fn used_model(v: &Value) -> bool {
    v["num_turns"].as_u64().unwrap_or(0) > 0 || v["total_cost_usd"].as_f64().unwrap_or(0.0) > 0.0
}

/// Contoh baris: `Current week (all models): 45% used · resets Dec 26, 6am (Asia/Jakarta)`
fn parse_claude(text: &str) -> Vec<Limit> {
    text.lines()
        .filter_map(|line| {
            let (label, rest) = line.trim().strip_prefix("Current ")?.split_once(": ")?;
            let used: f32 = rest.split_once('%')?.0.trim().parse().ok()?;
            let label = match label {
                "session" => "5 jam".to_string(),
                "week (all models)" | "week" => "Mingguan".to_string(),
                other => other
                    .trim_start_matches("week (")
                    .trim_end_matches(')')
                    .to_string(),
            };
            let reset = match rest.split_once("resets ") {
                Some((_, r)) => {
                    let r = r.split(" (").next().unwrap_or(r).trim();
                    parse_claude_time(r).map_or_else(|| Reset::Text(r.into()), Reset::At)
                }
                None => Reset::Unknown,
            };
            Some(Limit {
                label,
                remaining: left(used),
                reset,
            })
        })
        .collect()
}

/// `Dec 22, 3:10pm`, `Dec 26, 6am`, atau `3:10pm` (hari ini).
fn parse_claude_time(s: &str) -> Option<Local> {
    let now = Local::now();
    let (month, day, clock) = match s.split_once(", ") {
        Some((date, clock)) => {
            let (m, d) = date.split_once(' ')?;
            const M: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
            let i = M.find(m.get(..3)?).filter(|i| i % 3 == 0)?;
            (i as u16 / 3 + 1, d.parse().ok()?, clock)
        }
        None => (now.month, now.day, s),
    };
    let (digits, pm) = match clock.strip_suffix("pm") {
        Some(c) => (c, true),
        None => (clock.strip_suffix("am")?, false),
    };
    let (h, m) = digits.split_once(':').unwrap_or((digits, "0"));
    let h: u16 = h.trim().parse().ok().filter(|h| (1..=12).contains(h))?;
    Some(Local {
        month,
        day,
        hour: h % 12 + if pm { 12 } else { 0 },
        minute: m.parse().ok()?,
    })
}

fn fetch_codex(exe: &Path) -> Result<Vec<Limit>, String> {
    let mut child = spawn(command(exe).arg("app-server").stdin(Stdio::piped()))?;
    let mut stdin = child.0.stdin.take().ok_or("stdin tidak tersedia")?;
    let stdout = child.0.stdout.take().ok_or("stdout tidak tersedia")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut send = |v: Value| writeln!(stdin, "{v}").map_err(|_| "app-server berhenti");
    let client = json!({"name": "usage-overlay", "title": "Usage Overlay", "version": env!("CARGO_PKG_VERSION")});
    send(json!({"id": 1, "method": "initialize", "params": {"clientInfo": client}}))?;

    let deadline = Instant::now() + TIMEOUT;
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        let line = rx.recv_timeout(wait).map_err(|_| "tidak ada respons")?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match v["id"].as_u64() {
            Some(1) => {
                send(json!({"method": "initialized"}))?;
                send(json!({"id": 2, "method": "account/rateLimits/read"}))?;
            }
            Some(2) if v["error"].is_object() => return Err("belum login?".into()),
            Some(2) => return Ok(parse_codex(&v["result"]["rateLimits"])),
            _ => {}
        }
    }
}

fn parse_codex(limits: &Value) -> Vec<Limit> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let w = &limits[key];
            let used = w["usedPercent"].as_f64()? as f32;
            let label = match w["windowDurationMins"].as_u64() {
                Some(10080) => "Mingguan".into(),
                Some(m) if m >= 1440 => format!("{} hari", m / 1440),
                Some(m) => format!("{} jam", m.div_ceil(60)),
                None => "Limit".into(),
            };
            let reset = w["resetsAt"]
                .as_i64()
                .and_then(Local::from_epoch)
                .map_or(Reset::Unknown, Reset::At);
            Some(Limit {
                label,
                remaining: left(used),
                reset,
            })
        })
        .collect()
}

/// Contoh baris di terminal (reset kosong bila kuota utuh):
/// `Gemini Models          Weekly Limit Remaining     81%   2026-12-28 08:54 +07`
/// Saat keluarannya dialihkan ke program lain, kolomnya dipisah tab dan waktunya
/// menyatu, jadi jenis limit dikenali dari katanya, bukan dari pemisah kolom.
fn parse_gemini(text: &str) -> Vec<Limit> {
    let mut limits: Vec<Limit> = text
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once('%')?;
            let words: Vec<&str> = before.split_whitespace().collect();
            let (value, names) = words.split_last()?;
            let remaining: f32 = value.parse().ok()?;
            let names = names.join(" ");
            let names = names
                .trim_end_matches(" Remaining")
                .trim_end_matches(" Limit");
            let (group, window) = if let Some(group) = names.strip_suffix("Five Hour") {
                (group.trim(), "5 jam")
            } else if let Some(group) = names.strip_suffix("Weekly") {
                (group.trim(), "Mingguan")
            } else {
                (names, "")
            };
            let label = match group {
                "" | "Gemini Models" => window.to_string(),
                "Claude and GPT models" => format!("Claude/GPT {}", window.to_lowercase()),
                other => format!("{other} {window}"),
            };
            let reset = match after.trim() {
                "" => Reset::Unknown,
                r => parse_gemini_time(r).map_or_else(|| Reset::Text(r.into()), Reset::At),
            };
            let label = label.trim().to_string();
            Some(Limit {
                label,
                remaining: remaining.clamp(0.0, 100.0),
                reset,
            })
        })
        .collect();
    // Samakan urutan dengan agent lain: jendela 5 jam dulu, per grup.
    limits.sort_by_key(|l| {
        (
            l.label.starts_with("Claude/GPT"),
            !l.label.ends_with("5 jam"),
        )
    });
    limits
}

/// `2026-12-28 08:54 +07` atau RFC 3339 (`2026-12-28T01:54:00Z`), menjadi waktu lokal.
fn parse_gemini_time(s: &str) -> Option<Local> {
    let (date, rest) = s.trim().split_once(['T', ' ', '\t'])?;
    let mut date = date.split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month: u16 = date.next()?.parse().ok()?;
    let day: u16 = date.next()?.parse().ok()?;
    let rest = rest.trim();
    let split = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(split);
    let mut clock = clock.trim().split(':');
    let hour: u16 = clock.next()?.parse().ok()?;
    let minute: u16 = clock.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let offset_minutes: i64 = match zone.split_whitespace().next() {
        // Tanpa zona waktu: anggap sudah lokal.
        None => {
            return Some(Local {
                month,
                day,
                hour,
                minute,
            })
        }
        Some("Z") => 0,
        Some(z) => {
            let digits: String = z.chars().filter(char::is_ascii_digit).collect();
            let hours: i64 = digits.get(..2)?.parse().ok()?;
            let minutes: i64 = digits.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
            (hours * 60 + minutes) * if z.starts_with('-') { -1 } else { 1 }
        }
    };
    let minutes =
        days_since_epoch(year, month as i64, day as i64) * 1440 + hour as i64 * 60 + minute as i64
            - offset_minutes;
    Local::from_epoch(minutes * 60)
}

/// Hari sejak 1970-01-01 pada kalender Gregorian.
fn days_since_epoch(year: i64, month: i64, day: i64) -> i64 {
    // Tahun dihitung mulai Maret supaya hari kabisat jatuh di akhir.
    let y = if month <= 2 { year - 1 } else { year };
    let m = (month + 9) % 12;
    let day_of_year = (153 * m + 2) / 5 + day - 1;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year - 719_468
}

fn left(used: f32) -> f32 {
    (100.0 - used).clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_lines() {
        let l = parse_claude("intro\n\nCurrent session: 0% used · resets Dec 22, 3:10pm (Asia/Jakarta)\nCurrent week (all models): 45% used · resets Dec 26, 6am (Asia/Jakarta)\nCurrent week (Opus): 100% used\n\n  71% of your usage was at >150k context");
        assert_eq!(l.len(), 3);
        assert_eq!((l[0].label.as_str(), l[0].remaining), ("5 jam", 100.0));
        assert_eq!(
            l[0].reset,
            Reset::At(Local {
                month: 12,
                day: 22,
                hour: 15,
                minute: 10
            })
        );
        assert_eq!((l[1].label.as_str(), l[1].remaining), ("Mingguan", 55.0));
        assert_eq!(
            l[1].reset,
            Reset::At(Local {
                month: 12,
                day: 26,
                hour: 6,
                minute: 0
            })
        );
        assert_eq!(
            (l[2].label.as_str(), l[2].remaining, &l[2].reset),
            ("Opus", 0.0, &Reset::Unknown)
        );
    }

    #[test]
    fn claude_midnight_and_noon() {
        assert_eq!(parse_claude_time("Jan 1, 12am").unwrap().hour, 0);
        assert_eq!(parse_claude_time("Jan 1, 12:30pm").unwrap().hour, 12);
        assert_eq!(parse_claude_time("besok"), None);
    }

    #[test]
    fn claude_detects_model_call() {
        assert!(used_model(&json!({"num_turns": 1, "total_cost_usd": 0.35})));
        assert!(!used_model(&json!({"num_turns": 0, "total_cost_usd": 0})));
    }

    #[test]
    fn codex_windows() {
        let l = parse_codex(&json!({
            "primary": {"usedPercent": 30, "windowDurationMins": 300, "resetsAt": 1797921499},
            "secondary": {"usedPercent": 26, "windowDurationMins": 10080, "resetsAt": null}
        }));
        assert_eq!((l[0].label.as_str(), l[0].remaining), ("5 jam", 70.0));
        assert!(matches!(l[0].reset, Reset::At(_)));
        assert_eq!((l[1].label.as_str(), l[1].remaining), ("Mingguan", 74.0));
        assert!(parse_codex(&json!({"primary": null})).is_empty());
    }

    #[test]
    fn gemini_rows() {
        // Keluaran asli agy 1.6.1 di terminal.
        let terminal = "Quota:
Gemini Models          Weekly Limit Remaining     81%   2026-12-28 08:54 +07
Gemini Models          Five Hour Limit Remaining  64%   2026-12-22 12:38 +07
Claude and GPT models  Weekly Limit Remaining     100%
Claude and GPT models  Five Hour Limit Remaining  100%
";
        // Perkiraan bentuk saat dialihkan: kolom dipisah tab, waktu menyatu.
        let piped = "Gemini Models\tWeekly Limit Remaining\t81%\t2026-12-28T01:54:00Z
Gemini Models\tFive Hour Limit Remaining\t64%\t2026-12-22T12:38:00+07:00
Claude and GPT models\tWeekly Limit Remaining\t100%\t
Claude and GPT models\tFive Hour Limit Remaining\t100%
";
        let at = |epoch| Reset::At(Local::from_epoch(epoch).unwrap());
        let limit = |label: &str, remaining, reset| Limit {
            label: label.into(),
            remaining,
            reset,
        };
        for text in [terminal, piped] {
            assert_eq!(
                parse_gemini(text),
                [
                    limit("5 jam", 64.0, at(1_797_917_880)),
                    limit("Mingguan", 81.0, at(1_798_422_840)),
                    limit("Claude/GPT 5 jam", 100.0, Reset::Unknown),
                    limit("Claude/GPT mingguan", 100.0, Reset::Unknown),
                ]
            );
        }
    }

    #[test]
    fn gemini_time_variants() {
        let expected = Local::from_epoch(1_798_422_840);
        for s in [
            "2026-12-28T01:54:00.123Z",
            "2026-12-28T08:54:00+0700",
            "2026-12-27 20:54 -05",
        ] {
            assert_eq!(parse_gemini_time(s), expected, "{s}");
        }
        assert_eq!(parse_gemini_time("in 3 days"), None);
        assert_eq!(days_since_epoch(1970, 1, 1), 0);
        assert_eq!(
            days_since_epoch(2028, 3, 1) - days_since_epoch(2028, 2, 28),
            2
        );
    }
}
