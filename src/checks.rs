use crate::models::{OpstartKader, Reizigersdienst, Treinwijzigingen, Vsm};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub severity: Severity,
    pub message: String,
}

impl Finding {
    fn error(message: impl Into<String>) -> Self {
        Finding {
            severity: Severity::Error,
            message: message.into(),
        }
    }
    fn warning(message: impl Into<String>) -> Self {
        Finding {
            severity: Severity::Warning,
            message: message.into(),
        }
    }
    fn info(message: impl Into<String>) -> Self {
        Finding {
            severity: Severity::Info,
            message: message.into(),
        }
    }
}

/// Parses a slash-separated bup_tijd pattern (e.g. "21/51") into minute
/// values, skipping any parts that aren't valid two-digit minutes rather
/// than panicking - malformed parts are reported separately by
/// check_malformed_bup_tijd.
fn parse_times(s: &str) -> Vec<i32> {
    s.split('/')
        .filter_map(|p| p.trim().parse::<i32>().ok())
        .filter(|m| (0..60).contains(m))
        .collect()
}

/// Verleggen toelichting text is free-form ("V +1", "V. +1", "V+.2 ivm
/// keertijd", "Bij omgeleide ICE ri Asd, V+1 ivm opvolgconflict ICE", "A/V
/// ipv K en +1 ivm opvolging 6000 op Gd", ...) - the offset is a signed
/// integer that can appear anywhere in the string, not just as a prefix, and
/// may have stray punctuation/whitespace between the sign and the digits.
/// So scan for the first `[+-]` followed (after optional '.'/' ') by digits,
/// rather than anchoring at the start.
fn parse_verleggen_offset(toelichting: &str) -> Option<i32> {
    let chars: Vec<char> = toelichting.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '+' || chars[i] == '-' {
            let sign = if chars[i] == '+' { 1 } else { -1 };
            let mut j = i + 1;
            while j < chars.len() && (chars[j] == '.' || chars[j] == ' ') {
                j += 1;
            }
            let start = j;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > start {
                let digits: String = chars[start..j].iter().collect();
                if let Ok(n) = digits.parse::<i32>() {
                    return Some(sign * n);
                }
            }
        }
        i += 1;
    }
    None
}

/// A recognized empty/replacement-train number: the modern "20xxxx" (6
/// digits) convention, or a genuine "29xxx"-style extra-service number (5
/// digits starting with 29). Anything else (old "7xxxx"/"40xxxx" formats, a
/// bare real series number, etc.) is flagged.
fn is_recognized_inleggen_number(s: &str) -> bool {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    (digits.len() == 6 && digits.starts_with("20")) || (digits.len() == 5 && digits.starts_with("29"))
}

pub fn run_all_checks(vsm: &Vsm) -> Vec<Finding> {
    let mut findings = Vec::new();

    check_structural_fields(vsm, &mut findings);
    check_duplicate_verstoord_gebied(vsm, &mut findings);
    check_treinwijziging_endpoints(vsm, &mut findings);
    check_missing_vv_on_complete_disruption(vsm, &mut findings);
    check_missing_treinwijziging_for_kering(vsm, &mut findings);
    // Disabled for now: too many false positives (opstartKaders is often
    // incomplete/absent even for series that legitimately run through the
    // disrupted area), see e.g. the serie 9500 case flagged against real data.
    // check_unnecessary_blijft_rijden(vsm, &mut findings);
    check_bup_tijd_collision(vsm, &mut findings);
    check_malformed_bup_tijd(vsm, &mut findings);
    check_pattern_length_mismatch(vsm, &mut findings);
    check_inleggen_numbering(vsm, &mut findings);
    check_inleggen_pairing(vsm, &mut findings);
    check_kering_drp_against_opstartkaders(vsm, &mut findings);
    check_kering_drp_matches_cancellation(vsm, &mut findings);
    check_kering_missing_spoor(vsm, &mut findings);
    check_verleggen_offset(vsm, &mut findings);
    check_spoorwijziging_missing_spoor(vsm, &mut findings);
    check_duplicate_volgnummer(vsm, &mut findings);
    check_orphaned_opstartkaders(vsm, &mut findings);

    findings
}

fn reizigersdienst_series<'a>(r: &'a Reizigersdienst) -> &'a str {
    r.op_van.treinserie.beginnummer.as_str()
}

// ---------------------------------------------------------------------
// 1. VSM-level structural sanity
// ---------------------------------------------------------------------
fn check_structural_fields(vsm: &Vsm, findings: &mut Vec<Finding>) {
    if vsm.id.trim().is_empty() {
        findings.push(Finding::error("VSM heeft geen ID."));
    }
    if vsm.maatregel.trim().is_empty() {
        findings.push(Finding::error("VSM heeft geen maatregel-code."));
    }
    if vsm
        .geldigheid_vanaf
        .as_deref()
        .unwrap_or("")
        .trim()
        .is_empty()
    {
        findings.push(Finding::warning("VSM heeft geen geldigheidVanaf datum."));
    }
    if vsm.periode_geldig.is_empty() {
        findings.push(Finding::warning(
            "VSM heeft geen periodeGeldig (geldige dagen) opgegeven.",
        ));
    }
    let no_reizigersdienst = vsm
        .reizigersdienst
        .as_ref()
        .map(|r| r.is_empty())
        .unwrap_or(true);
    let no_wijzigingen = vsm
        .treinwijzigingen
        .as_ref()
        .map(|t| t.is_empty())
        .unwrap_or(true);
    if no_reizigersdienst && no_wijzigingen {
        findings.push(Finding::warning(
            "VSM heeft geen reizigersdienst en geen treinwijzigingen - lijkt leeg.",
        ));
    }
    if vsm.verstoord_gebied.is_none() && vsm.begrenzingspunt_uitval.is_none() {
        findings.push(Finding::warning(
            "VSM heeft geen verstoordGebied en geen begrenzingspuntUitval - onduidelijk welk gebied is gestremd.",
        ));
    }
}

/// Seen in the wild (VSM Hfd01/94004): verstoordGebied.dienstregelpunten
/// listing the same code twice. This isn't harmless - a downstream consumer
/// that pathfinds a chain between consecutive points can fail to resolve a
/// trivial same-node "path", silently collapsing the disrupted-area list to
/// empty.
fn check_duplicate_verstoord_gebied(vsm: &Vsm, findings: &mut Vec<Finding>) {
    if let Some(vg) = &vsm.verstoord_gebied {
        let codes: Vec<String> = vg
            .dienstregelpunten
            .iter()
            .map(|d| d.code.to_uppercase())
            .collect();
        let unique: HashSet<&String> = codes.iter().collect();
        if !codes.is_empty() && unique.len() < codes.len() {
            findings.push(Finding::error(format!(
                "verstoordGebied.dienstregelpunten bevat dubbele waarden: {:?}. Dit kan padvinding tussen gestremde punten laten mislukken.",
                codes
            )));
        }
    }
}

// ---------------------------------------------------------------------
// 2. Treinwijzigingen
// ---------------------------------------------------------------------
/// A treinwijziging without a richting ("v.v.") is a legitimate one-way
/// entry - but only if it actually names a from/to pair. Without both
/// endpoints there's no way to tell which direction, or which trains, it's
/// even meant to apply to.
fn check_treinwijziging_endpoints(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(wijzigingen) = &vsm.treinwijzigingen else {
        return;
    };
    for w in wijzigingen {
        if w.op_dienstregelpunt.trim().is_empty() || w.naar_dienstregelpunt.trim().is_empty() {
            findings.push(Finding::error(format!(
                "Treinwijziging voor serie {} heeft geen volledig op/naar-traject gespecificeerd (op='{}', naar='{}').",
                w.treinserie.beginnummer, w.op_dienstregelpunt, w.naar_dienstregelpunt
            )));
        }
    }
}

fn is_complete_disruption(vsm: &Vsm) -> bool {
    vsm.stremming
        .as_ref()
        .map(|s| s.code.eq_ignore_ascii_case("VBU") || s.code.eq_ignore_ascii_case("VBS"))
        .unwrap_or(false)
}

/// Under a full blockage (VBU/VBS - baanvak or baanvlak volledig gestremd),
/// a train can't drive across the closure from *either* direction, so the
/// closed segment must be cancelled both ways: one "v.v." treinwijziging,
/// or a complementary pair of one-way entries (op->naar and naar->op) for
/// the same series/segment. If only one direction is cancelled, a train
/// could still be dispatched into the closure from the uncovered side.
///
/// Exception: a series with an "Overgang" entry in reizigersdienst isn't
/// cancelled in that direction at all - it's handed off onto a different
/// series number via an omleidingsroute that avoids the disrupted
/// dienstregelpunten entirely, so it never actually enters the closure.
/// Confirmed against real data: 07.000_90782.json has only a one-way
/// (Shl->Asd) treinwijziging for serie 9100, but the Asd-bound direction is
/// an Overgang onto serie 209100 which reroutes via Wgm - not a missing
/// treinwijziging.
fn check_missing_vv_on_complete_disruption(vsm: &Vsm, findings: &mut Vec<Finding>) {
    if !is_complete_disruption(vsm) {
        return;
    }
    let stremming_code = vsm.stremming.as_ref().map(|s| s.code.as_str()).unwrap_or("");
    let Some(wijzigingen) = &vsm.treinwijzigingen else {
        return;
    };

    let overgang_series: HashSet<&str> = vsm
        .reizigersdienst
        .as_ref()
        .map(|r| {
            r.iter()
                .filter(|x| x.actie_soort == "Overgang")
                .flat_map(|x| {
                    std::iter::once(x.op_van.treinserie.beginnummer.as_str()).chain(
                        x.naar
                            .treinserie
                            .as_ref()
                            .map(|t| t.beginnummer.as_str()),
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    let mut groups: HashMap<(String, String, String), Vec<&Treinwijzigingen>> = HashMap::new();
    for w in wijzigingen {
        let a = w.op_dienstregelpunt.trim().to_uppercase();
        let b = w.naar_dienstregelpunt.trim().to_uppercase();
        if a.is_empty() || b.is_empty() {
            continue; // reported separately by check_treinwijziging_endpoints
        }
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        groups
            .entry((w.treinserie.beginnummer.clone(), lo, hi))
            .or_default()
            .push(w);
    }

    let mut keys: Vec<_> = groups.keys().cloned().collect();
    keys.sort();
    for key in keys {
        let entries = &groups[&key];
        let (serie, a, b) = &key;
        if overgang_series.contains(serie.as_str()) {
            continue;
        }
        let has_vv = entries.iter().any(|w| {
            w.richting
                .as_deref()
                .map(|r| r.eq_ignore_ascii_case("v.v."))
                .unwrap_or(false)
        });
        if has_vv {
            continue;
        }
        let has_forward = entries
            .iter()
            .any(|w| w.op_dienstregelpunt.trim().eq_ignore_ascii_case(a));
        let has_backward = entries
            .iter()
            .any(|w| w.op_dienstregelpunt.trim().eq_ignore_ascii_case(b));
        if !(has_forward && has_backward) {
            findings.push(Finding::error(format!(
                "Serie {} tussen {} en {}: stremming is {} (volledige stremming), maar er is geen 'v.v.' of complementair paar treinwijzigingen voor beide rijrichtingen - een trein zou de stremming vanuit de andere richting nog in kunnen rijden.",
                serie, a, b, stremming_code
            )));
        }
    }
}

/// A series that has its own "Blijft Rijden" entry isn't being cancelled at
/// all - it keeps running, just with a reconfigured turnaround - so it's
/// correct for it to have no "Opheffen" treinwijziging. Confirmed against
/// real data: 07.010_94576.json has Keren entries for series 8200 and 8300
/// with no matching treinwijziging, but both series also have an explicit
/// Blijft Rijden entry, which is why there's nothing to cancel.
///
/// These series normally turn into a *different* series number at Asd
/// (a "doorlopende dienst" - e.g. 2600 becomes 1500) rather than reversing
/// under their own number. A Kering entry naming one of them at Asd just
/// means it now turns into itself instead of continuing as its usual paired
/// series - that pairing change doesn't need its own Opheffen
/// treinwijziging. Confirmed against real data: 08.510_94063.json has a
/// Kering for serie 2600 at Asd with no treinwijziging of its own; the
/// cancellation that matters is filed under 1500 instead.
const ASD_THROUGH_PAIRED_SERIES: &[&str] = &["4600", "5800", "2600", "1500", "4800", "5400"];

fn check_missing_treinwijziging_for_kering(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let wijziging_series: HashSet<&str> = vsm
        .treinwijzigingen
        .as_ref()
        .map(|w| w.iter().map(|x| x.treinserie.beginnummer.as_str()).collect())
        .unwrap_or_default();
    let blijft_rijden_series: HashSet<&str> = reizigersdienst
        .iter()
        .filter(|x| x.actie_soort == "Blijft Rijden")
        .map(|x| x.op_van.treinserie.beginnummer.as_str())
        .collect();
    let mut reported = HashSet::new();
    for r in reizigersdienst {
        if r.actie_soort == "Keren" {
            let serie = reizigersdienst_series(r);
            if wijziging_series.contains(serie) || blijft_rijden_series.contains(serie) {
                continue;
            }
            if r.op_van.dienstregelpunt.eq_ignore_ascii_case("Asd")
                && ASD_THROUGH_PAIRED_SERIES.contains(&serie)
            {
                continue;
            }
            if reported.insert(serie) {
                findings.push(Finding::warning(format!(
                    "Kering gespecificeerd voor serie {} bij {}, maar geen treinwijziging (opheffing) gevonden voor deze serie.",
                    serie, r.op_van.dienstregelpunt
                )));
            }
        }
    }
}

/// A Blijft Rijden entry doesn't need a treinwijziging to exempt it - that's
/// backwards, since "keeps running" is the opposite of "cancelled" and the
/// two need not name the same series at all. The real cross-check is
/// opstartKaders: it's the authoritative list of series actually being
/// reorganized around this disruption. A Blijft Rijden entry for a series
/// that isn't in opstartKaders at all means there's no evidence that series
/// even runs through the disrupted area - claiming it "keeps running" is
/// then either meaningless or a leftover/copy-paste entry. (Confirmed
/// against real data: 01.410_92673.json has Blijft Rijden for series 3000
/// and 4000, neither in opstartKaders, both with an empty opVan
/// dienstregelpunt - exactly the suspicious pattern this check targets.)
/// Only runs when the VSM actually populates opstartKaders (often null) -
/// no data to cross-check against otherwise, so skip rather than guess.
#[allow(dead_code)]
fn check_unnecessary_blijft_rijden(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let Some(kaders) = &vsm.opstart_kaders else {
        return;
    };
    let kader_series: HashSet<&str> = kaders.iter().filter_map(|k| k.treinserie.as_deref()).collect();
    let mut reported = HashSet::new();
    for r in reizigersdienst {
        if r.actie_soort == "Blijft Rijden" {
            let serie = reizigersdienst_series(r);
            if !kader_series.contains(serie) && reported.insert(serie) {
                findings.push(Finding::warning(format!(
                    "Blijft Rijden gespecificeerd voor serie {}, maar deze serie komt niet voor in de opstartKaders - onduidelijk of deze serie daadwerkelijk door het gestremde gebied rijdt; mogelijk een overbodige Blijft Rijden-vermelding.",
                    serie
                )));
            }
        }
    }
}

/// The exact ambiguity this codebase had to correct for with a +30-minute
/// data-quality rule: a treinwijziging's bupTijd and a same-series Blijft
/// Rijden entry's bupTijd naming the *same* minute is a contradiction (is
/// that minute cancelled, or does it keep running?) that should be resolved
/// in the source data, not silently patched downstream.
fn check_bup_tijd_collision(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let Some(wijzigingen) = &vsm.treinwijzigingen else {
        return;
    };
    for w in wijzigingen {
        let Some(w_bup) = w.bup_tijd.as_deref().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let w_minutes = parse_times(w_bup);
        for r in reizigersdienst {
            if r.actie_soort != "Blijft Rijden" {
                continue;
            }
            if r.op_van.treinserie.beginnummer != w.treinserie.beginnummer {
                continue;
            }
            let Some(r_bup) = r.op_van.bup_tijd.as_deref().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            let r_minutes = parse_times(r_bup);
            let overlap: Vec<i32> = w_minutes
                .iter()
                .filter(|m| r_minutes.contains(m))
                .cloned()
                .collect();
            if !overlap.is_empty() {
                findings.push(Finding::error(format!(
                    "Serie {}: treinwijziging bupTijd '{}' en Blijft Rijden bupTijd '{}' bij {} overlappen op minuut/minuten {:?} - ambigu welke instantie geldt.",
                    w.treinserie.beginnummer, w_bup, r_bup, r.op_van.dienstregelpunt, overlap
                )));
            }
        }
    }
}

fn check_malformed_bup_tijd(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let mut check = |label: &str, serie: &str, drp: &str, raw: &str| {
        let parts: Vec<&str> = raw.split('/').map(|p| p.trim()).collect();
        let bad: Vec<&str> = parts
            .iter()
            .filter(|p| {
                !p.is_empty() && p.parse::<i32>().map(|m| !(0..60).contains(&m)).unwrap_or(true)
            })
            .cloned()
            .collect();
        if !bad.is_empty() {
            findings.push(Finding::error(format!(
                "{} voor serie {} bij {} heeft een onleesbare bupTijd '{}' (ongeldige waarde(n): {:?}).",
                label, serie, drp, raw, bad
            )));
        }
    };

    if let Some(reizigersdienst) = &vsm.reizigersdienst {
        for r in reizigersdienst {
            if let Some(bup) = r.op_van.bup_tijd.as_deref().filter(|s| !s.is_empty()) {
                check(
                    &r.actie_soort,
                    &r.op_van.treinserie.beginnummer,
                    &r.op_van.dienstregelpunt,
                    bup,
                );
            }
            if let Some(bup) = r.naar.bup_tijd.as_deref().filter(|s| !s.is_empty()) {
                check(
                    &r.actie_soort,
                    &r.op_van.treinserie.beginnummer,
                    &r.op_van.dienstregelpunt,
                    bup,
                );
            }
        }
    }
    if let Some(wijzigingen) = &vsm.treinwijzigingen {
        for w in wijzigingen {
            if let Some(bup) = w.bup_tijd.as_deref().filter(|s| !s.is_empty()) {
                check(
                    "Treinwijziging",
                    &w.treinserie.beginnummer,
                    &w.op_dienstregelpunt,
                    bup,
                );
            }
        }
    }
}

/// The half-hourly-pattern index-alignment bug this codebase had to fix:
/// when a Kering's aankomst and vertrek bupTijd patterns have a different
/// number of slash-separated values (e.g. "21/51" arriving but only "39"
/// departing), any code that zips them together by position either panics,
/// truncates silently, or misaligns every slot after the first.
fn check_pattern_length_mismatch(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort == "Keren" {
            if let (Some(a), Some(v)) = (
                r.op_van.bup_tijd.as_deref().filter(|s| !s.is_empty()),
                r.naar.bup_tijd.as_deref().filter(|s| !s.is_empty()),
            ) {
                let a_n = a.split('/').count();
                let v_n = v.split('/').count();
                if a_n != v_n {
                    findings.push(Finding::error(format!(
                        "Kering voor serie {} bij {}: aankomst bupTijd '{}' ({} waarden) en vertrek bupTijd '{}' ({} waarden) hebben een ongelijk aantal patronen.",
                        r.op_van.treinserie.beginnummer, r.op_van.dienstregelpunt, a, a_n, v, v_n
                    )));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------
// 3. Inleggen (empty/extra trains)
// ---------------------------------------------------------------------
fn check_inleggen_numbering(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort == "Inleggen" {
            let serie = &r.op_van.treinserie.beginnummer;
            if !is_recognized_inleggen_number(serie) {
                findings.push(Finding::warning(format!(
                    "Inleggen-trein bij {} gebruikt niet-standaard nummering '{}' (verwacht 20xxxx of 29xxx formaat).",
                    r.op_van.dienstregelpunt, serie
                )));
            }
        }
    }
}

fn check_inleggen_pairing(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let inleggen: Vec<&Reizigersdienst> = reizigersdienst
        .iter()
        .filter(|r| r.actie_soort == "Inleggen")
        .collect();
    for r in &inleggen {
        let Some(naar_drp) = &r.naar.dienstregelpunt else {
            continue;
        };
        let serie = &r.op_van.treinserie.beginnummer;
        let has_return = inleggen.iter().any(|o| {
            &o.op_van.treinserie.beginnummer == serie
                && o.op_van.dienstregelpunt.eq_ignore_ascii_case(naar_drp)
        });
        if !has_return {
            findings.push(Finding::info(format!(
                "Inleggen-rit serie {} van {} naar {} heeft geen bijbehorende terugrit (Inleggen van {} terug) gevonden in deze VSM.",
                serie, r.op_van.dienstregelpunt, naar_drp, naar_drp
            )));
        }
    }
}

// ---------------------------------------------------------------------
// 4. Turnarounds (Keren) vs. opstartKaders / cancellation drp / tracks
// ---------------------------------------------------------------------
fn check_kering_drp_against_opstartkaders(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let Some(kaders) = &vsm.opstart_kaders else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort != "Keren" {
            continue;
        }
        let serie = &r.op_van.treinserie.beginnummer;
        let matching_kaders: Vec<&OpstartKader> = kaders
            .iter()
            .filter(|k| k.treinserie.as_deref() == Some(serie.as_str()))
            .collect();
        if matching_kaders.is_empty() {
            continue;
        }
        let drp = r.op_van.dienstregelpunt.to_uppercase();
        let matches_any = matching_kaders.iter().any(|k| {
            k.van
                .as_deref()
                .map(|v| v.eq_ignore_ascii_case(&drp))
                .unwrap_or(false)
                || k.naar
                    .as_deref()
                    .map(|n| n.eq_ignore_ascii_case(&drp))
                    .unwrap_or(false)
        });
        if !matches_any {
            let expected: Vec<String> = matching_kaders
                .iter()
                .map(|k| {
                    format!(
                        "{}<->{}",
                        k.van.as_deref().unwrap_or("?"),
                        k.naar.as_deref().unwrap_or("?")
                    )
                })
                .collect();
            findings.push(Finding::warning(format!(
                "Kering voor serie {} vindt plaats bij {}; dit is geen van beide eindpunten van de opstartKaders-route(s) {} voor deze serie.",
                serie,
                r.op_van.dienstregelpunt,
                expected.join(", ")
            )));
        }
    }
}

fn check_kering_drp_matches_cancellation(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let Some(wijzigingen) = &vsm.treinwijzigingen else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort != "Keren" {
            continue;
        }
        let serie = &r.op_van.treinserie.beginnummer;
        let drp = r.op_van.dienstregelpunt.to_uppercase();
        // Same ASD_THROUGH_PAIRED_SERIES exception as
        // check_missing_treinwijziging_for_kering: these series turn into a
        // different series number at Asd under normal operations, so a
        // Kering naming one of them at Asd is unrelated to whatever
        // op/naar segment their actual treinwijziging (if any) cancels.
        if drp == "ASD" && ASD_THROUGH_PAIRED_SERIES.contains(&serie.as_str()) {
            continue;
        }
        for w in wijzigingen
            .iter()
            .filter(|w| &w.treinserie.beginnummer == serie)
        {
            let from = w.op_dienstregelpunt.to_uppercase();
            let to = w.naar_dienstregelpunt.to_uppercase();
            if drp != from && drp != to {
                findings.push(Finding::warning(format!(
                    "Kering voor serie {} vindt plaats bij {}, maar de treinwijziging voor deze serie specificeert {} -> {} (geen overeenkomstig punt).",
                    serie, r.op_van.dienstregelpunt, w.op_dienstregelpunt, w.naar_dienstregelpunt
                )));
            }
        }
    }
}

fn check_kering_missing_spoor(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort != "Keren" {
            continue;
        }
        if r.op_van.spoor.as_deref().unwrap_or("").trim().is_empty() {
            findings.push(Finding::error(format!(
                "Kering (aankomst) voor serie {} bij {} heeft geen aankomstspoor opgegeven.",
                r.op_van.treinserie.beginnummer, r.op_van.dienstregelpunt
            )));
        }
        if r.naar.spoor.as_deref().unwrap_or("").trim().is_empty() {
            findings.push(Finding::error(format!(
                "Kering (vertrek) voor serie {} bij {} heeft geen vertrekspoor opgegeven.",
                r.op_van.treinserie.beginnummer, r.op_van.dienstregelpunt
            )));
        }
    }
}

// ---------------------------------------------------------------------
// 5. Verleggen / Spoorwijziging
// ---------------------------------------------------------------------
fn check_verleggen_offset(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort == "Verleggen" {
            let has_offset = r
                .toelichting
                .as_deref()
                .map(|t| parse_verleggen_offset(t).is_some())
                .unwrap_or(false);
            if !has_offset {
                findings.push(Finding::error(format!(
                    "Verleggen voor serie {} bij {} heeft geen leesbare tijdsverschuiving in de toelichting ('{}').",
                    r.op_van.treinserie.beginnummer,
                    r.op_van.dienstregelpunt,
                    r.toelichting.as_deref().unwrap_or("")
                )));
            }
        }
    }
}

fn check_spoorwijziging_missing_spoor(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    for r in reizigersdienst {
        if r.actie_soort == "Spoorwijziging"
            && r.op_van.spoor.as_deref().unwrap_or("").trim().is_empty()
        {
            findings.push(Finding::error(format!(
                "Spoorwijziging voor serie {} bij {} heeft geen (nieuw) spoor opgegeven.",
                r.op_van.treinserie.beginnummer, r.op_van.dienstregelpunt
            )));
        }
    }
}

// ---------------------------------------------------------------------
// 6. Data integrity
// ---------------------------------------------------------------------
fn check_duplicate_volgnummer(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };
    let mut seen = HashSet::new();
    for r in reizigersdienst {
        if !seen.insert(r.volgnummer) {
            findings.push(Finding::warning(format!(
                "Dubbel volgnummer {} gevonden binnen reizigersdienst.",
                r.volgnummer
            )));
        }
    }
}

fn check_orphaned_opstartkaders(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(kaders) = &vsm.opstart_kaders else {
        return;
    };
    let mut mentioned: HashSet<String> = HashSet::new();
    if let Some(r) = &vsm.reizigersdienst {
        for x in r {
            mentioned.insert(x.op_van.treinserie.beginnummer.clone());
        }
    }
    if let Some(w) = &vsm.treinwijzigingen {
        for x in w {
            mentioned.insert(x.treinserie.beginnummer.clone());
        }
    }
    for k in kaders {
        let Some(serie) = &k.treinserie else { continue };
        // Skip generic entries like "Internationale reizigerstrein" / "Goederentrein".
        if !serie.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if !mentioned.contains(serie) {
            findings.push(Finding::info(format!(
                "Serie {} staat in opstartKaders ({} -> {}) maar wordt nergens genoemd in reizigersdienst of treinwijzigingen.",
                serie,
                k.van.as_deref().unwrap_or("?"),
                k.naar.as_deref().unwrap_or("?")
            )));
        }
    }
}
