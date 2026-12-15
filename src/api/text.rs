use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::types::{AttoDto, BranchableShort, NormattivaAtto};

static URN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)urn:nir:[^\\s\"'<>]+").unwrap());
static URN_DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d{4}-\d{2}-\d{2}").unwrap());
// Minimum API-accepted form: urn:nir:<emettitore>:<tipo>:<YYYY-MM-DD>;<num>
// Both <emettitore> and <tipo> must be non-empty and contain no trailing dot.
static URN_VALID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^urn:nir:[a-z][a-z0-9.]*[a-z0-9]:[a-z][a-z0-9.]*[a-z0-9]:\d{4}-\d{2}-\d{2};[a-z0-9.\-]+$",
    )
    .unwrap()
});
// Recoverable: has a parseable `:YYYY-MM-DD;<num>` suffix, regardless of the
// emettitore/tipo segments. Used to keep malformed URNs as candidates that
// `resolve_malformed_urn` may rebuild.
static URN_RECOVERABLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^urn:nir:.*:\d{4}-\d{2}-\d{2};[a-z0-9.\-]+$").unwrap());
// Captures (yyyy, mm, dd, num) from any malformed URN whose tail is intact.
static URN_TAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r":(\d{4})-(\d{2})-(\d{2});([a-zA-Z0-9.\-]+)$").unwrap());

static TAG_BR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
static TAG_BLOCK_END_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</(?:p|div|li|tr|h[1-6])>").unwrap());
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static ENTITY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)&(?:#(\d+)|#x([0-9a-f]+)|([a-z]+));").unwrap());
static SPACES_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]+").unwrap());
static MULTI_NEWLINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());
#[allow(dead_code)]
static FILENAME_SANITIZE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^a-zA-Z0-9._\-]").unwrap());
static FALLBACK_SANITIZE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^a-zA-Z0-9_\-]").unwrap());
#[allow(dead_code)]
static URN_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^urn:nir:").unwrap());
static SPACE_DASH_RUN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s-]+").unwrap());
static WS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

static NAMED_ENTITIES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    HashMap::from([
        ("amp", "&"),
        ("lt", "<"),
        ("gt", ">"),
        ("quot", "\""),
        ("apos", "'"),
        ("nbsp", " "),
        ("agrave", "à"),
        ("egrave", "è"),
        ("igrave", "ì"),
        ("ograve", "ò"),
        ("ugrave", "ù"),
    ])
});

static DENOMINATION_URN_MAP: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    HashMap::from([
        ("COSTITUZIONE", "costituzione"),
        ("DECRETO", "decreto"),
        ("DECRETO DEL CAPO DEL GOVERNO", "decreto.capo.governo"),
        (
            "DECRETO DEL CAPO PROVVISORIO DELLO STATO",
            "decreto.capo.provvisorio.stato",
        ),
        ("DECRETO DEL DUCE", "decreto.duce"),
        (
            "DECRETO DEL PRESIDENTE DEL CONSIGLIO DEI MINISTRI",
            "decreto.presidente.consiglio.ministri",
        ),
        (
            "DECRETO DEL PRESIDENTE DELLA REPUBBLICA",
            "decreto.presidente.repubblica",
        ),
        ("DECRETO LEGISLATIVO", "decreto.legislativo"),
        (
            "DECRETO LEGISLATIVO DEL CAPO PROVVISORIO DELLO STATO",
            "decreto.legislativo.capo.provvisorio.stato",
        ),
        (
            "DECRETO LEGISLATIVO LUOGOTENENZIALE",
            "decreto.legislativo.luogotenenziale",
        ),
        (
            "DECRETO LEGISLATIVO PRESIDENZIALE",
            "decreto.legislativo.presidenziale",
        ),
        ("DECRETO LUOGOTENENZIALE", "decreto.luogotenenziale"),
        ("DECRETO MINISTERIALE", "decreto.ministeriale"),
        ("DECRETO PRESIDENZIALE", "decreto.presidenziale"),
        ("DECRETO REALE", "regio.decreto"),
        ("DECRETO-LEGGE", "decreto.legge"),
        (
            "DECRETO-LEGGE LUOGOTENENZIALE",
            "decreto.legge.luogotenenziale",
        ),
        ("DELIBERAZIONE", "deliberazione"),
        ("LEGGE", "legge"),
        ("LEGGE COSTITUZIONALE", "legge.costituzionale"),
        ("ORDINANZA", "ordinanza"),
        ("REGIO DECRETO", "regio.decreto"),
        ("REGIO DECRETO-LEGGE", "regio.decreto.legge"),
        ("REGIO DECRETO LEGISLATIVO", "regio.decreto.legislativo"),
        ("REGOLAMENTO", "regolamento"),
    ])
});

pub fn urn_date(urn: &str) -> Option<String> {
    URN_DATE_RE.find(urn).map(|m| m.as_str().to_string())
}

/// True when the URN (with any version/article suffix stripped) matches
/// the minimum form accepted by the Normattiva API.
///
/// Rejects malformed harvested URNs like `urn:nir:::1895-02-21;70`,
/// `urn:nir::regolamento:1909-06-14;442`, or `urn:nir:ministero.:decreto:…`
/// that would otherwise return HTTP 400 "urn assente o non valido".
pub fn is_well_formed_urn(urn: &str) -> bool {
    // strip any version/article suffix before checking the base
    let base = urn.split(['@', '!']).next().unwrap_or(urn);
    URN_VALID_RE.is_match(base)
}

/// True when the URN has a parseable date+number suffix and so can be fed to
/// `resolve_malformed_urn` for an API-side lookup. Strictly weaker than
/// `is_well_formed_urn` — every well-formed URN is also recoverable.
pub fn is_recoverable_urn(urn: &str) -> bool {
    let base = urn.split(['@', '!']).next().unwrap_or(urn);
    URN_RECOVERABLE_RE.is_match(base)
}

/// Parsed date + number tail extracted from a (possibly malformed) URN.
#[derive(Debug, Clone)]
pub struct UrnTail {
    pub year: String,
    pub month: String,
    pub day: String,
    pub num: String,
}

/// Parse the date+number tail of a URN. Works on malformed URNs as long as
/// `:YYYY-MM-DD;<num>` is intact at the end. Returns None otherwise.
pub fn parse_urn_tail(urn: &str) -> Option<UrnTail> {
    let base = urn.split(['@', '!']).next().unwrap_or(urn);
    let caps = URN_TAIL_RE.captures(base)?;
    Some(UrnTail {
        year: caps.get(1)?.as_str().to_string(),
        month: caps.get(2)?.as_str().to_string(),
        day: caps.get(3)?.as_str().to_string(),
        num: caps.get(4)?.as_str().to_string(),
    })
}

/// Tie-breaker hint: the `tipo` segment of a malformed URN, if present.
///
/// Examples:
///   urn:nir:::1895-02-21;70                      → None
///   urn:nir::regolamento:1909-06-14;442          → Some("regolamento")
///   urn:nir:ministero.:decreto:1910-12-22;6710   → Some("decreto")
///   urn:nir:presidente.repubblica:decreto:...    → Some("decreto")
pub fn denomination_hint(urn: &str) -> Option<String> {
    let base = urn.split(['@', '!']).next().unwrap_or(urn);
    let segs: Vec<&str> = base.split(':').collect();
    // urn:nir:<emettitore>:<tipo>:<date>;<num> → 5 colon-separated segments
    if segs.len() < 5 {
        return None;
    }
    let tipo = segs[3].trim().trim_end_matches('.');
    if tipo.is_empty() {
        None
    } else {
        Some(tipo.to_string())
    }
}

/// Look up the canonical URN denomination form for an act's
/// `denominazioneAtto` value (uppercase). Falls back to a dot-joined form.
pub fn denomination_to_urn_form(denom_upper: &str) -> String {
    DENOMINATION_URN_MAP
        .get(denom_upper)
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            SPACE_DASH_RUN_RE
                .replace_all(&denom_upper.to_lowercase(), ".")
                .to_string()
        })
}

/// Extract unique law-level URN references from HTML content.
/// Strips article-level fragments (after `~`) and deduplicates.
/// `before_date` filters URNs whose embedded date is strictly before that date
/// (URNs without a parseable date are kept conservatively).
pub fn extract_urns(
    html: &str,
    self_codice: Option<&str>,
    before_date: Option<&str>,
) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let self_lc = self_codice.map(|s| s.to_lowercase());

    for m in URN_RE.find_iter(html) {
        let raw = m.as_str();
        let law_level = raw.split('~').next().unwrap_or(raw).to_lowercase();

        // Keep both well-formed and recoverable URNs; the cross-ref dispatch
        // canonicalises malformed ones via ricerca/avanzata before fetching.
        // URNs without a parseable date+number tail are unrecoverable junk.
        if !is_recoverable_urn(&law_level) {
            continue;
        }

        if let Some(self_lc) = &self_lc {
            if law_level.contains(self_lc) {
                continue;
            }
        }

        if let Some(before) = before_date {
            if let Some(d) = urn_date(&law_level) {
                if d.as_str() >= before {
                    continue;
                }
            }
        }

        if seen.insert(law_level.clone()) {
            out.push(law_level);
        }
    }

    out
}

#[allow(dead_code)]
pub fn urn_to_file_name(urn: &str) -> String {
    let stripped = URN_PREFIX_RE.replace(urn, "");
    let safe = FILENAME_SANITIZE_RE.replace_all(&stripped, "_");
    format!("{safe}.txt")
}

/// Build a Normattiva URN from act metadata. Returns None when required fields are missing.
pub fn build_act_urn(act: &NormattivaAtto) -> Option<String> {
    let denom_raw = act.denominazione_atto.as_deref()?.trim().to_uppercase();
    if denom_raw.is_empty() {
        return None;
    }

    let urn_denom = DENOMINATION_URN_MAP
        .get(denom_raw.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            SPACE_DASH_RUN_RE
                .replace_all(&denom_raw.to_lowercase(), ".")
                .to_string()
        });

    let year = act.anno_provvedimento.as_ref()?;
    let num = act.numero_provvedimento.as_ref()?;
    let month = act.mese_provvedimento.as_deref().unwrap_or("01");
    let day = act.giorno_provvedimento.as_deref().unwrap_or("01");
    let mm = pad2(month);
    let dd = pad2(day);

    Some(format!("urn:nir:stato:{urn_denom}:{year}-{mm}-{dd};{num}"))
}

fn pad2(s: &str) -> String {
    if s.len() >= 2 {
        s.to_string()
    } else {
        format!("{:0>2}", s)
    }
}

/// Hard stop for one history directory. Wider trees are what made GitHub
/// maintenance fail on the flat layout.
pub const HISTORY_DIR_CAP: usize = 5_000;

const HISTORY_ROOT_FILES: &[&str] = &[".gitignore", "commit-index.tsv", "NOTICE"];
const CONSTITUTION_STEM: &str = "costituzione-0-del-00-00-0";

/// Directory for a history basename. Enactment dates stay in `by-date/YYYY/MM`.
/// The constitution has no real date in its name, so it lives in
/// `by-date/constitution`. Lapsed-act markers (`.decaduto`) go to
/// `expired-by-code/XX`. Root metadata stays at the root. The basename itself
/// is unchanged, so a later rewrite of this file stays in the same directory.
///
/// `scripts/rewrite_history_shards.py` and the OpenNorme builders duplicate
/// this rule. Keep them in step.
pub fn shard_path(basename: &str) -> String {
    if HISTORY_ROOT_FILES.contains(&basename) {
        return basename.to_string();
    }
    let stem = basename.split('.').next().unwrap_or(basename);
    if stem == CONSTITUTION_STEM {
        return format!("by-date/constitution/{basename}");
    }
    if let Some((year, month)) = enactment_year_month(stem) {
        return format!("by-date/{year}/{month}/{basename}");
    }
    let prefix: String = basename.chars().take(2).collect();
    let prefix = if prefix.is_empty() {
        "_".to_string()
    } else {
        prefix
    };
    if basename.ends_with(".decaduto") {
        return format!("expired-by-code/{prefix}/{basename}");
    }
    format!("by-date/undated/{prefix}/{basename}")
}

/// `...-del-DD-MM-YYYY` at the end of the stem, with a 4-digit year.
fn enactment_year_month(stem: &str) -> Option<(&str, &str)> {
    let tail = stem.rsplit_once("-del-")?.1;
    let mut parts = tail.split('-');
    let day = parts.next()?;
    let month = parts.next()?;
    let year = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if day.len() == 2
        && month.len() == 2
        && year.len() == 4
        && day.bytes().all(|b| b.is_ascii_digit())
        && month.bytes().all(|b| b.is_ascii_digit())
        && year.bytes().all(|b| b.is_ascii_digit())
    {
        Some((year, month))
    } else {
        None
    }
}

/// `{denomination}-{number}-del-{DD}-{MM}-{YYYY}.txt`, with an ID-derived fallback.
pub fn build_file_name(
    denomination: Option<&str>,
    number: Option<&str>,
    day: Option<&str>,
    month: Option<&str>,
    year: Option<&str>,
    fallback_id: &str,
) -> String {
    if denomination.is_none() && number.is_none() && day.is_none() {
        let safe = FALLBACK_SANITIZE_RE.replace_all(fallback_id, "_");
        return format!("{safe}.txt");
    }
    let prefix = denomination
        .map(|d| WS_RE.replace_all(&d.to_lowercase(), "-").to_string())
        .unwrap_or_else(|| "atto".to_string());
    let num = number.unwrap_or("sn");
    let dd = pad2(day.unwrap_or("00"));
    let mm = pad2(month.unwrap_or("00"));
    let yyyy = year.unwrap_or("0000");
    format!("{prefix}-{num}-del-{dd}-{mm}-{yyyy}.txt")
}

/// Convenience: build a filename from the AttoDto detail-endpoint shape.
pub fn atto_file_name(atto: &AttoDto, fallback_id: &str) -> String {
    let day = atto.giorno_provvedimento.map(|n| n.to_string());
    let month = atto.mese_provvedimento.map(|n| n.to_string());
    let year = atto.anno_provvedimento.map(|n| n.to_string());
    let num = atto.numero_provvedimento.map(|n| n.to_string());

    build_file_name(
        atto.tipo_provvedimento_descrizione.as_deref(),
        num.as_deref(),
        day.as_deref(),
        month.as_deref(),
        year.as_deref(),
        fallback_id,
    )
}

pub fn html_to_plain_text(html: &str) -> String {
    let mut text = TAG_BR_RE.replace_all(html, "\n").to_string();
    text = TAG_BLOCK_END_RE.replace_all(&text, "\n").to_string();
    text = TAG_RE.replace_all(&text, "").to_string();

    text = ENTITY_RE
        .replace_all(&text, |caps: &regex::Captures<'_>| {
            if let Some(dec) = caps.get(1) {
                if let Ok(n) = dec.as_str().parse::<u32>() {
                    if let Some(c) = char::from_u32(n) {
                        return c.to_string();
                    }
                }
            }
            if let Some(hex) = caps.get(2) {
                if let Ok(n) = u32::from_str_radix(hex.as_str(), 16) {
                    if let Some(c) = char::from_u32(n) {
                        return c.to_string();
                    }
                }
            }
            if let Some(name) = caps.get(3) {
                let key = name.as_str().to_lowercase();
                if let Some(rep) = NAMED_ENTITIES.get(key.as_str()) {
                    return (*rep).to_string();
                }
            }
            caps.get(0).unwrap().as_str().to_string()
        })
        .to_string();

    text = SPACES_RE.replace_all(&text, " ").to_string();
    text = MULTI_NEWLINE_RE.replace_all(&text, "\n\n").to_string();
    text.trim().to_string()
}

pub fn to_plain_text(atto: &AttoDto) -> (String, String) {
    let raw = atto
        .testo_in_vigore
        .clone()
        .or_else(|| atto.articolo_html.clone())
        .unwrap_or_default();
    let plain = if raw.is_empty() {
        String::new()
    } else {
        html_to_plain_text(&raw)
    };
    (raw, plain)
}

/// Resolution of a branchable provisional act type (DL / RDL / DLL / DLCPS),
/// or `None` when the act is terminal-on-emanation (commit directly on `history`).
///
/// The `deadline_days` captures the legal regime's automatic decadenza:
/// `Some(n)` = lapse after n days from `data_gu`; `None` = no automatic
/// decadenza (e.g. pre-1926 RDL, 1944–46 DLL/DLCPS waiting for the
/// L. 561/1956 sanatoria).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchableTypeInfo {
    pub short: BranchableShort,
    pub deadline_days: Option<u32>,
}

/// Cut-off date for L. 100/1926: regio decreti-legge published from this date
/// onward are subject to the ~2-year conversion window introduced by that law.
const L_100_1926_EFFECTIVE: &str = "1926-02-09";

/// Inclusive `data_gu` window for the 1944–46 `DECRETO-LEGGE LUOGOTENENZIALE` cohort
/// (L. 561/1956 sanatoria). WWI measures share the denomination but fall outside.
pub const DLL_COHORT_FROM: &str = "1944-06-25";
pub const DLL_COHORT_TO: &str = "1947-12-31";

/// True when `data_gu` is in the DLL/DLCPS sanatoria cohort (10-char date prefix).
pub fn is_dll_cohort_date(data_gu: &str) -> bool {
    date_in_range(data_gu, DLL_COHORT_FROM, DLL_COHORT_TO)
}

fn date_in_range(date: &str, from: &str, to: &str) -> bool {
    let p = date.get(..10).unwrap_or(date);
    p >= from && p <= to
}

/// Resolve the act to a branch namespace + decadenza deadline, or `None` when
/// the act should be committed directly on `history` without a provisional
/// branch.
pub fn resolve_branchable_type(act: &NormattivaAtto) -> Option<BranchableTypeInfo> {
    // Modern decreto-legge: PDL code is the most reliable signal.
    if act.tipo_provvedimento_codice.as_deref() == Some("PDL") {
        return Some(BranchableTypeInfo {
            short: BranchableShort::Dl,
            deadline_days: Some(60),
        });
    }

    let denom_upper = act.denominazione_atto.as_deref()?.trim().to_uppercase();
    if denom_upper.is_empty() {
        return None;
    }

    match denom_upper.as_str() {
        "DECRETO-LEGGE" => Some(BranchableTypeInfo {
            short: BranchableShort::Dl,
            deadline_days: Some(60),
        }),
        "REGIO DECRETO-LEGGE" => {
            // Post-1926: L. 100/1926 imposes a ~2-year conversion window.
            // Pre-1926 ("catastrofali"): no automatic decadenza — wait for
            // an explicit ratifying law (or abrogation flag).
            let in_force_date = act.data_gu.as_str();
            let post_l100 = is_date_ge(in_force_date, L_100_1926_EFFECTIVE);
            Some(BranchableTypeInfo {
                short: BranchableShort::Rdl,
                deadline_days: if post_l100 { Some(730) } else { None },
            })
        }
        "DECRETO-LEGGE LUOGOTENENZIALE" => {
            // Only the 1944–46 cohort uses dll + sanatoria. WWI decreto-legge
            // luogotenenziali share this denomination but commit on history.
            if is_dll_cohort_date(&act.data_gu) {
                Some(BranchableTypeInfo {
                    short: BranchableShort::Dll,
                    deadline_days: None,
                })
            } else {
                None
            }
        }
        "DECRETO LEGISLATIVO DEL CAPO PROVVISORIO DELLO STATO" => {
            // 1946–47 transition; ratified en bloc by L. 561/1956.
            Some(BranchableTypeInfo {
                short: BranchableShort::Dlcps,
                deadline_days: None,
            })
        }
        _ => None,
    }
}

/// Compare two date-prefixed strings (e.g. `2024-12-30T00:00:00Z` vs
/// `2024-12-30`) by their leading 10-byte `YYYY-MM-DD` lexicographic prefix.
/// This matches the TS comparison semantics (string `>=`).
fn is_date_ge(a: &str, b: &str) -> bool {
    let ap = a.get(..10).unwrap_or(a);
    let bp = b.get(..10).unwrap_or(b);
    ap >= bp
}

/// **Deprecated.** Use [`resolve_branchable_type`].
///
/// Returns true when the act is a *modern* Decreto-Legge (PDL code or exact
/// denomination). Intentionally narrower than the previous substring check,
/// because `DECRETO-LEGGE` as a substring would also match `REGIO DECRETO-LEGGE`
/// and `DECRETO-LEGGE LUOGOTENENZIALE`, which are now routed via
/// `resolve_branchable_type`.
#[allow(dead_code)]
pub fn is_decreto_legge(act: &NormattivaAtto) -> bool {
    matches!(
        resolve_branchable_type(act),
        Some(BranchableTypeInfo {
            short: BranchableShort::Dl,
            ..
        })
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed_urn_classifier() {
        // Reject malformed harvested URNs (these otherwise return HTTP 400).
        assert!(!is_well_formed_urn("urn:nir:::1895-02-21;70"));
        assert!(!is_well_formed_urn("urn:nir::regolamento:1909-06-14;442"));
        assert!(!is_well_formed_urn(
            "urn:nir:ministero.:decreto:1910-12-22;6710"
        ));
        // Accept canonical forms, including with version/article suffixes.
        assert!(is_well_formed_urn("urn:nir:stato:legge:2020-01-15;123"));
        assert!(is_well_formed_urn(
            "urn:nir:stato:legge:2020-01-15;123@originale"
        ));
        assert!(is_well_formed_urn(
            "urn:nir:stato:legge:2020-01-15;123!vig=2021-01-01"
        ));
        assert!(is_well_formed_urn(
            "urn:nir:stato:decreto.legislativo.luogotenenziale:1944-12-31;1"
        ));
        assert!(is_well_formed_urn("urn:nir:stato:legge:2020-01-15;150-bis"));
        // Non-canonical but parsable (presidente.repubblica:decreto): accept,
        // because the API may still resolve it.
        assert!(is_well_formed_urn(
            "urn:nir:presidente.repubblica:decreto:1973-09-29;598"
        ));
    }

    #[test]
    fn parses_urn_tail_for_all_observed_shapes() {
        let cases = [
            ("urn:nir:::1895-02-21;70", "1895", "02", "21", "70"),
            (
                "urn:nir::regolamento:1909-06-14;442",
                "1909",
                "06",
                "14",
                "442",
            ),
            (
                "urn:nir:ministero.:decreto:1910-12-22;6710",
                "1910",
                "12",
                "22",
                "6710",
            ),
            (
                "urn:nir:presidente.repubblica:decreto:1973-09-29;598",
                "1973",
                "09",
                "29",
                "598",
            ),
            (
                "urn:nir:stato:legge:2020-01-15;150-bis",
                "2020",
                "01",
                "15",
                "150-bis",
            ),
            (
                "urn:nir:stato:legge:2020-01-15;123!vig=2021-01-01",
                "2020",
                "01",
                "15",
                "123",
            ),
            (
                "urn:nir:stato:legge:2020-01-15;123@originale",
                "2020",
                "01",
                "15",
                "123",
            ),
        ];
        for (urn, y, m, d, n) in cases {
            let t = parse_urn_tail(urn).unwrap_or_else(|| panic!("no tail for {urn}"));
            assert_eq!(
                (
                    t.year.as_str(),
                    t.month.as_str(),
                    t.day.as_str(),
                    t.num.as_str()
                ),
                (y, m, d, n),
                "case {urn}"
            );
        }
        assert!(parse_urn_tail("urn:nir:not-a-urn").is_none());
        assert!(parse_urn_tail("urn:nir:::no-date;here").is_none());
    }

    #[test]
    fn denomination_hint_extracts_tipo_segment() {
        assert_eq!(denomination_hint("urn:nir:::1895-02-21;70"), None);
        assert_eq!(
            denomination_hint("urn:nir::regolamento:1909-06-14;442"),
            Some("regolamento".into()),
        );
        assert_eq!(
            denomination_hint("urn:nir:ministero.:decreto:1910-12-22;6710"),
            Some("decreto".into()),
        );
        assert_eq!(
            denomination_hint("urn:nir:stato:legge:2020-01-15;123"),
            Some("legge".into()),
        );
    }

    #[test]
    fn recoverable_urn_classifier() {
        assert!(is_recoverable_urn("urn:nir:::1895-02-21;70"));
        assert!(is_recoverable_urn("urn:nir::regolamento:1909-06-14;442"));
        assert!(is_recoverable_urn("urn:nir:stato:legge:2020-01-15;123"));
        assert!(is_recoverable_urn(
            "urn:nir:stato:legge:2020-01-15;123!vig=2021-01-01"
        ));
        assert!(!is_recoverable_urn("urn:nir:not-a-urn"));
        assert!(!is_recoverable_urn("urn:nir:::no-date;here"));
    }

    #[test]
    fn extract_urns_keeps_recoverable_drops_unrecoverable() {
        // Recoverable malformed URNs (with parseable date+number tail) are
        // kept as candidates for downstream resolveMalformedUrn. URNs without
        // a parseable tail are dropped as unrecoverable junk.
        let html = "see urn:nir:::1895-02-21;70 and \
            urn:nir:stato:legge:1900-01-15;42 \
            and urn:nir::regolamento:1909-06-14;442 \
            and urn:nir:not-a-urn";
        let mut got = extract_urns(html, None, None);
        got.sort();
        let mut want = vec![
            "urn:nir:::1895-02-21;70".to_string(),
            "urn:nir::regolamento:1909-06-14;442".to_string(),
            "urn:nir:stato:legge:1900-01-15;42".to_string(),
        ];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn extracts_law_level_urns_dedup() {
        let html = r#"see urn:nir:stato:legge:1900-01-15;42~art1 and urn:nir:stato:legge:1900-01-15;42~art2"#;
        assert_eq!(
            extract_urns(html, None, None),
            vec!["urn:nir:stato:legge:1900-01-15;42".to_string()]
        );
    }

    #[test]
    fn extracts_filters_by_self_codice() {
        let html = "urn:nir:stato:legge:1900-01-15;42 and urn:nir:stato:legge:1901-02-01;7";
        // self_codice matched as substring (lowercase), so the date pattern "1900-01-15" suffices
        let out = extract_urns(html, Some("1900-01-15"), None);
        assert_eq!(out, vec!["urn:nir:stato:legge:1901-02-01;7".to_string()]);
    }

    #[test]
    fn extracts_filters_by_date() {
        let html = "urn:nir:stato:legge:1900-01-15;42 urn:nir:stato:legge:2025-01-01;9";
        let out = extract_urns(html, None, Some("2000-01-01"));
        assert_eq!(out, vec!["urn:nir:stato:legge:1900-01-15;42".to_string()]);
    }

    #[test]
    fn html_strips_tags_and_entities() {
        // `</p>` → \n and `<br/>` → \n yields \n\n between segments.
        let s = html_to_plain_text("<p>caff&egrave; &amp; t&#232;</p><br/>fine");
        assert_eq!(s, "caffè & tè\n\nfine");
    }

    #[test]
    fn build_act_urn_round_trips() {
        let act = NormattivaAtto {
            denominazione_atto: Some("LEGGE".to_string()),
            anno_provvedimento: Some("2020".to_string()),
            mese_provvedimento: Some("1".to_string()),
            giorno_provvedimento: Some("5".to_string()),
            numero_provvedimento: Some("123".to_string()),
            ..Default::default()
        };
        assert_eq!(
            build_act_urn(&act),
            Some("urn:nir:stato:legge:2020-01-05;123".to_string())
        );
    }

    #[test]
    fn shard_path_uses_enactment_date_and_keeps_basename() {
        assert_eq!(
            shard_path("legge-1593-del-11-04-1935.txt"),
            "by-date/1935/04/legge-1593-del-11-04-1935.txt"
        );
        assert_eq!(
            shard_path("legge-1593-del-11-04-1935.allegato-1.txt"),
            "by-date/1935/04/legge-1593-del-11-04-1935.allegato-1.txt"
        );
        assert_eq!(
            shard_path("decreto-legislativo-10-del-19-01-2026.txt.modifiedby"),
            "by-date/2026/01/decreto-legislativo-10-del-19-01-2026.txt.modifiedby"
        );
        assert_eq!(
            shard_path("000G0058.decaduto"),
            "expired-by-code/00/000G0058.decaduto"
        );
        assert_eq!(shard_path("commit-index.tsv"), "commit-index.tsv");
        assert_eq!(
            shard_path("costituzione-0-del-00-00-0.txt"),
            "by-date/constitution/costituzione-0-del-00-00-0.txt"
        );
        assert_eq!(
            shard_path("costituzione-0-del-00-00-0.txt.modifiedby"),
            "by-date/constitution/costituzione-0-del-00-00-0.txt.modifiedby"
        );
    }

    #[test]
    fn urn_to_file_name_strips_prefix_and_sanitises() {
        assert_eq!(
            urn_to_file_name("urn:nir:stato:legge:2020-01-15;123"),
            "stato_legge_2020-01-15_123.txt"
        );
    }

    #[test]
    fn detects_decreto_legge() {
        let mut act = NormattivaAtto {
            tipo_provvedimento_codice: Some("PDL".to_string()),
            ..Default::default()
        };
        assert!(is_decreto_legge(&act));
        act.tipo_provvedimento_codice = None;
        act.denominazione_atto = Some("DECRETO-LEGGE".to_string());
        assert!(is_decreto_legge(&act));
        act.denominazione_atto = Some("LEGGE".to_string());
        assert!(!is_decreto_legge(&act));
        // Crucially: `is_decreto_legge` is now narrow — RDL/DLL must NOT match.
        act.denominazione_atto = Some("REGIO DECRETO-LEGGE".to_string());
        assert!(!is_decreto_legge(&act));
        act.denominazione_atto = Some("DECRETO-LEGGE LUOGOTENENZIALE".to_string());
        assert!(!is_decreto_legge(&act));
    }

    #[test]
    fn modern_dl_resolves_to_60_days() {
        let act = NormattivaAtto {
            tipo_provvedimento_codice: Some("PDL".to_string()),
            data_gu: "2024-12-30T00:00:00Z".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_branchable_type(&act),
            Some(BranchableTypeInfo {
                short: BranchableShort::Dl,
                deadline_days: Some(60),
            })
        );
    }

    #[test]
    fn rdl_post_l100_1926_has_730_day_deadline() {
        let act = NormattivaAtto {
            denominazione_atto: Some("REGIO DECRETO-LEGGE".to_string()),
            data_gu: "1926-03-15".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_branchable_type(&act),
            Some(BranchableTypeInfo {
                short: BranchableShort::Rdl,
                deadline_days: Some(730),
            })
        );
    }

    #[test]
    fn rdl_pre_l100_1926_has_no_automatic_deadline() {
        // Pre-1926 RDL: catastrofali — branch waits for explicit ratification.
        let act = NormattivaAtto {
            denominazione_atto: Some("REGIO DECRETO-LEGGE".to_string()),
            data_gu: "1925-12-01".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_branchable_type(&act),
            Some(BranchableTypeInfo {
                short: BranchableShort::Rdl,
                deadline_days: None,
            })
        );
    }

    #[test]
    fn rdl_on_cutover_day_is_post_l100() {
        // 1926-02-09 itself counts as post-L. 100/1926 (>= comparison).
        let act = NormattivaAtto {
            denominazione_atto: Some("REGIO DECRETO-LEGGE".to_string()),
            data_gu: "1926-02-09".to_string(),
            ..Default::default()
        };
        let info = resolve_branchable_type(&act).unwrap();
        assert_eq!(info.deadline_days, Some(730));
    }

    #[test]
    fn wwi_decreto_legge_luogotenenziale_not_branchable() {
        let act = NormattivaAtto {
            denominazione_atto: Some("DECRETO-LEGGE LUOGOTENENZIALE".to_string()),
            data_gu: "1916-08-27".to_string(),
            ..Default::default()
        };
        assert!(resolve_branchable_type(&act).is_none());
    }

    #[test]
    fn decreto_luogotenenziale_1916_not_branchable() {
        let act = NormattivaAtto {
            denominazione_atto: Some("DECRETO LUOGOTENENZIALE".to_string()),
            data_gu: "1916-12-21".to_string(),
            ..Default::default()
        };
        assert!(resolve_branchable_type(&act).is_none());
    }

    #[test]
    fn dll_waits_for_sanatoria() {
        // 1944–46 cohort awaits L. 17 aprile 1956 n. 561 (no auto-decadenza).
        let act = NormattivaAtto {
            denominazione_atto: Some("DECRETO-LEGGE LUOGOTENENZIALE".to_string()),
            data_gu: "1945-04-15".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_branchable_type(&act),
            Some(BranchableTypeInfo {
                short: BranchableShort::Dll,
                deadline_days: None,
            })
        );
    }

    #[test]
    fn dlcps_waits_for_sanatoria() {
        let act = NormattivaAtto {
            denominazione_atto: Some(
                "DECRETO LEGISLATIVO DEL CAPO PROVVISORIO DELLO STATO".to_string(),
            ),
            data_gu: "1947-03-20".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_branchable_type(&act),
            Some(BranchableTypeInfo {
                short: BranchableShort::Dlcps,
                deadline_days: None,
            })
        );
    }

    #[test]
    fn legge_returns_no_branchable_info() {
        let act = NormattivaAtto {
            denominazione_atto: Some("LEGGE".to_string()),
            data_gu: "2024-01-01".to_string(),
            ..Default::default()
        };
        assert!(resolve_branchable_type(&act).is_none());
    }
}
