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
    /// Which check found it, in a few words. Filled in by run_all_checks.
    pub check: &'static str,
    pub severity: Severity,
    pub message: String,
}

impl Finding {
    fn error(message: impl Into<String>) -> Self {
        Finding {
            check: "",
            severity: Severity::Error,
            message: message.into(),
        }
    }
    fn warning(message: impl Into<String>) -> Self {
        Finding {
            check: "",
            severity: Severity::Warning,
            message: message.into(),
        }
    }
    fn info(message: impl Into<String>) -> Self {
        Finding {
            check: "",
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

/// Strips the "20" ghost/empty-stock prefix from a 6-digit series number
/// (e.g. "208400" -> "8400"), returning the series unchanged for anything
/// else (a bare real series, a "29xxx" number, or anything malformed).
/// This is the inverse of the "20xxxx" convention checked by
/// is_recognized_inleggen_number, and lets code compare a real series
/// number against its own empty-stock alias.
fn real_series(s: &str) -> &str {
    if s.len() == 6 && s.starts_with("20") && s.chars().all(|c| c.is_ascii_digit()) {
        &s[2..]
    } else {
        s
    }
}

/// Builds an undirected adjacency map, keyed by "real" series number (see
/// real_series), of series linked by an Overgang entry somewhere in this
/// VSM's reizigersdienst - i.e. one series continuing onward as another
/// (e.g. serie 8400 turning into serie 8100 partway through its empty
/// stock working, seen in the wild as an Overgang chain like
/// 8400 -> 208400 -> 208100 -> 8100). Self-links (a series "turning into"
/// its own ghost number, e.g. 9100 -> 209100) are not recorded, since they
/// don't establish a cross-series relationship.
fn build_series_families(reizigersdienst: &[Reizigersdienst]) -> HashMap<String, HashSet<String>> {
    let mut adj: HashMap<String, HashSet<String>> = HashMap::new();
    for r in reizigersdienst {
        if r.actie_soort != "Overgang" {
            continue;
        }
        let Some(naar_serie) = r.naar.treinserie.as_ref() else {
            continue;
        };
        let from = real_series(&r.op_van.treinserie.beginnummer).to_string();
        let to = real_series(&naar_serie.beginnummer).to_string();
        if from == to {
            continue;
        }
        adj.entry(from.clone()).or_default().insert(to.clone());
        adj.entry(to).or_default().insert(from);
    }
    adj
}

/// Returns every "real" series number reachable from `start` (inclusive) by
/// following Overgang links, e.g. given 8400 <-> 8100 in `adj`,
/// series_family(adj, "8400") == {"8400", "8100"}. A series with no
/// Overgang links of its own just returns a single-element set containing
/// itself.
fn series_family(adj: &HashMap<String, HashSet<String>>, start: &str) -> HashSet<String> {
    let mut visited = HashSet::new();
    let mut stack = vec![start.to_string()];
    visited.insert(start.to_string());
    while let Some(cur) = stack.pop() {
        if let Some(neighbors) = adj.get(&cur) {
            for n in neighbors {
                if visited.insert(n.clone()) {
                    stack.push(n.clone());
                }
            }
        }
    }
    visited
}

pub fn run_all_checks(vsm: &Vsm) -> Vec<Finding> {
    let mut findings = Vec::new();

    let mut run = |name: &'static str, check: fn(&Vsm, &mut Vec<Finding>)| {
        let before = findings.len();
        check(vsm, &mut findings);
        for finding in &mut findings[before..] {
            finding.check = name;
        }
    };

    run("Ontbrekende basisgegevens", check_structural_fields);
    run("Dubbel punt in verstoord gebied", check_duplicate_verstoord_gebied);
    run("Treinwijziging zonder volledig traject", check_treinwijziging_endpoints);
    run("Opheffing dekt niet beide richtingen", check_missing_vv_on_complete_disruption);
    run("Kering zonder treinwijziging", check_missing_treinwijziging_for_kering);
    // Disabled for now: too many false positives (opstartKaders is often
    // incomplete/absent even for series that legitimately run through the
    // disrupted area), see e.g. the serie 9500 case flagged against real data.
    // check_unnecessary_blijft_rijden(vsm, &mut findings);
    run("Opheffen en blijft rijden op zelfde minuut", check_bup_tijd_collision);
    run("Onleesbare bupTijd", check_malformed_bup_tijd);
    run("Kering met ongelijk aantal tijden", check_pattern_length_mismatch);
    run("Inleggen met afwijkend nummer", check_inleggen_numbering);
    run("Inleggen zonder terugrit", check_inleggen_pairing);
    run("Kering past niet bij opstartkaders", check_kering_drp_against_opstartkaders);
    run("Kering past niet bij treinwijziging", check_kering_drp_matches_cancellation);
    run("Kering zonder spoor", check_kering_missing_spoor);
    run("Twee keringen op één spoor", check_kering_track_occupation_conflict);
    run("Verleggen zonder leesbare tijd", check_verleggen_offset);
    run("Spoorwijziging zonder spoor", check_spoorwijziging_missing_spoor);
    run("Dubbel volgnummer", check_duplicate_volgnummer);
    run("Serie alleen in opstartkaders", check_orphaned_opstartkaders);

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
///
/// The numbers are those of the 2027 timetable (from 13-12-2026). In the 2026
/// numbers of the examples above these were 4600, 5800, 2600, 1500, 4800 and
/// 5400; matched by the stretches the VSMs of both years cancel them over.
const ASD_THROUGH_PAIRED_SERIES: &[&str] = &["5300", "5400", "2300", "1900", "4800", "4900"];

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
    // A series can turn into a different series partway through its empty
    // stock working - an Overgang chain like 8400 -> 208400 -> 208100 ->
    // 8100, where the same physical empty move continues under the new
    // series' own ghost number. Without accounting for that, the return
    // leg (now under 208100) looks unpaired against the outbound leg
    // (under 208400) even though it's the same working. series_families
    // groups series that are linked this way so the pairing check can
    // match across the whole family, not just the exact same number.
    let series_families = build_series_families(reizigersdienst);
    for r in &inleggen {
        let Some(naar_drp) = &r.naar.dienstregelpunt else {
            continue;
        };
        let serie = &r.op_van.treinserie.beginnummer;
        let family = series_family(&series_families, real_series(serie));
        let has_return = inleggen.iter().any(|o| {
            family.contains(real_series(&o.op_van.treinserie.beginnummer))
                && o.op_van.dienstregelpunt.eq_ignore_ascii_case(naar_drp)
        });
        if !has_return {
            findings.push(Finding::info(format!(
                "Inleggen-rit serie {} van {} naar {} heeft geen bijbehorende terugrit (Inleggen van {} terug, eventueel onder een gekoppelde serie) gevonden in deze VSM.",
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

/// Minimum minutes required between one train vacating a track and another
/// train occupying the same track at the same dienstregelpunt. E.g. a track
/// occupied until minute 11 allows another occupation starting at minute 13
/// (11 + this gap + 1).
const MIN_TRACK_GAP_MINUTES: i32 = 1;

/// Expands an inclusive, cyclic (mod 60) minute interval [start, end] into
/// the set of minutes it covers. bup_tijd describes a generic hourly
/// pattern rather than a specific date/time, so the clock wraps at the top
/// of the hour: `end < start` (after normalizing both to 0..59) means the
/// interval runs past minute 59 back to 0, not backwards.
fn cyclic_minute_range(start: i32, end: i32) -> HashSet<i32> {
    let mut set = HashSet::new();
    let target = end.rem_euclid(60);
    let mut m = start.rem_euclid(60);
    loop {
        set.insert(m);
        if m == target {
            break;
        }
        m = (m + 1) % 60;
    }
    set
}

/// True if a track occupied from `a_start` to `a_end`, expanded by
/// MIN_TRACK_GAP_MINUTES on both ends, overlaps another occupation from
/// `b_start` to `b_end`. E.g. occupied 8-15 excludes 7-16 (1-minute buffer
/// each side) - another occupation touching any minute in 7-16 conflicts;
/// only 17-through-6 is clear. Buffer is only applied to one side of the
/// comparison since expanding either side by the same amount and checking
/// raw overlap against the other is equivalent.
fn occupations_conflict(a_start: i32, a_end: i32, b_start: i32, b_end: i32) -> bool {
    let expanded = cyclic_minute_range(a_start - MIN_TRACK_GAP_MINUTES, a_end + MIN_TRACK_GAP_MINUTES);
    let other = cyclic_minute_range(b_start, b_end);
    !expanded.is_disjoint(&other)
}

/// A Kering's occupation of its track is the paired (arrival minute,
/// departure minute) for each repeat in its bup_tijd pattern - e.g.
/// opVan.bupTijd "26/56" + naar.bupTijd "33/03" means the track is occupied
/// 26->33 on one hourly repeat and 56->03 (wrapping past the hour) on the
/// next. Pairs up to the shorter of the two parsed lists - a length
/// mismatch between them is already reported separately by
/// check_pattern_length_mismatch, so it's not re-flagged here.
fn kering_occupations(r: &Reizigersdienst) -> Vec<(i32, i32)> {
    let Some(arr) = r.op_van.bup_tijd.as_deref() else {
        return Vec::new();
    };
    let Some(dep) = r.naar.bup_tijd.as_deref() else {
        return Vec::new();
    };
    parse_times(arr).into_iter().zip(parse_times(dep)).collect()
}

/// Strips the "40" empty/via-shunting-move ghost prefix from a 6-digit
/// series number (e.g. "407400" -> "7400"). Distinct from the "20xxxx"
/// empty-stock convention (real_series, which describes a working to
/// *another* station): this one shows up on Rangeren (and occasionally
/// Inleggen) entries that describe a Kering's train briefly running empty
/// to a headshunt/yard track at the *same* station and back, rather than
/// sitting still on one track for its whole turnaround.
fn strip_via_prefix(s: &str) -> &str {
    if s.len() == 6 && s.starts_with("40") && s.chars().all(|c| c.is_ascii_digit()) {
        &s[2..]
    } else {
        s
    }
}

/// Collects the Rangeren/Inleggen entries immediately following a Kering
/// entry (in reizigersdienst document order - confirmed the layout seen in
/// the wild, e.g. 01.220_88787.json: a Keren for serie 7400 at Bkl
/// immediately followed by two Rangeren entries for serie 407400) that
/// describe the same physical train's empty via-route at the same
/// dienstregelpunt. Stops at the first entry that doesn't match, so it
/// won't reach into a *different* Kering's own via-route block further
/// down the list.
fn via_route_chain(reizigersdienst: &[Reizigersdienst], kering_idx: usize) -> Vec<&Reizigersdienst> {
    let kering = &reizigersdienst[kering_idx];
    let drp = kering.op_van.dienstregelpunt.to_uppercase();
    let serie = kering.op_van.treinserie.beginnummer.as_str();
    let mut chain = Vec::new();
    for r in &reizigersdienst[kering_idx + 1..] {
        if (r.actie_soort != "Rangeren" && r.actie_soort != "Inleggen")
            || r.op_van.dienstregelpunt.to_uppercase() != drp
            || strip_via_prefix(&r.op_van.treinserie.beginnummer) != serie
        {
            break;
        }
        chain.push(r);
    }
    chain
}

/// One track's occupation windows produced by a single Kering entry.
struct TrackOccupation {
    spoor: String,
    windows: Vec<(i32, i32)>,
}

/// A Kering occupies its arrival track continuously from arrival to
/// departure - unless there's evidence (see via_route_chain) that the train
/// actually vacated to a headshunt/yard track and came back later, in which
/// case it's only on the arrival track until it leaves, and only on the
/// departure track from when it returns; the track sits empty in between.
/// Falls back to the old continuous-occupation model on the (single)
/// arrival track when no such evidence is found - the common case of a
/// train just sitting still for its whole turnaround.
fn kering_track_occupations(
    reizigersdienst: &[Reizigersdienst],
    kering_idx: usize,
) -> Vec<TrackOccupation> {
    let r = &reizigersdienst[kering_idx];
    let Some(arrival_spoor) = r.op_van.spoor.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let arrival_spoor = arrival_spoor.trim();
    let departure_spoor = r
        .naar
        .spoor
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim())
        .unwrap_or(arrival_spoor);

    let chain = via_route_chain(reizigersdienst, kering_idx);

    let vacate_bup = chain
        .iter()
        .find(|v| {
            v.op_van
                .spoor
                .as_deref()
                .map(|s| s.trim().eq_ignore_ascii_case(arrival_spoor))
                .unwrap_or(false)
        })
        .and_then(|v| v.op_van.bup_tijd.as_deref().filter(|s| !s.is_empty()));

    // Prefer the last via-leg's own arrival (naar) time as the return time;
    // some VSMs leave that field empty (e.g. 01.220_88787.json), in which
    // case its departure (opVan) time from the previous track is the best
    // available approximation - still much closer to the truth than the
    // Kering's own departure bupTijd, which is what this whole check exists
    // to avoid using here.
    let return_leg = chain.iter().rev().find(|v| {
        v.naar
            .spoor
            .as_deref()
            .map(|s| s.trim().eq_ignore_ascii_case(departure_spoor))
            .unwrap_or(false)
    });
    let return_bup = return_leg
        .and_then(|v| v.naar.bup_tijd.as_deref().filter(|s| !s.is_empty()))
        .or_else(|| return_leg.and_then(|v| v.op_van.bup_tijd.as_deref().filter(|s| !s.is_empty())));

    if let (Some(vacate), Some(ret), Some(arr_bup), Some(dep_bup)) = (
        vacate_bup,
        return_bup,
        r.op_van.bup_tijd.as_deref(),
        r.naar.bup_tijd.as_deref(),
    ) {
        let mut out = Vec::new();
        let arrival_windows: Vec<(i32, i32)> =
            parse_times(arr_bup).into_iter().zip(parse_times(vacate)).collect();
        if !arrival_windows.is_empty() {
            out.push(TrackOccupation {
                spoor: arrival_spoor.to_uppercase(),
                windows: arrival_windows,
            });
        }
        let departure_windows: Vec<(i32, i32)> =
            parse_times(ret).into_iter().zip(parse_times(dep_bup)).collect();
        if !departure_windows.is_empty() {
            out.push(TrackOccupation {
                spoor: departure_spoor.to_uppercase(),
                windows: departure_windows,
            });
        }
        return out;
    }

    // No (usable) via-route evidence - old single continuous-window model.
    let windows = kering_occupations(r);
    if windows.is_empty() {
        Vec::new()
    } else {
        vec![TrackOccupation {
            spoor: arrival_spoor.to_uppercase(),
            windows,
        }]
    }
}

/// The Dutch day names that can appear in a Kering's toelichting to
/// restrict which day(s) it applies to (e.g. "Vrijdag", "Zaterdag &
/// Zondag"). toelichting is otherwise free text (also carries unrelated
/// notes like "Kort keren! Niet omrangeren"), so this only extracts
/// whole-word day-name mentions rather than trying to parse the field in
/// general.
const DAY_NAMES: &[&str] = &[
    "maandag",
    "dinsdag",
    "woensdag",
    "donderdag",
    "vrijdag",
    "zaterdag",
    "zondag",
];

/// Extracts the set of day names mentioned in a toelichting string, e.g.
/// "Zaterdag & Zondag, Lsp naar Asb." -> {"zaterdag", "zondag"}. Also
/// matches the Dutch adverbial "-s" form ("Vrijdags" = "on Fridays", seen in
/// the wild in 01.520_94300.json). An empty result means no day name was
/// found in the text - could just as well mean "applies every day" as
/// "toelichting doesn't happen to mention a day", so callers must treat
/// that as unknown rather than as "no days" and not use it to rule out a
/// conflict.
fn toelichting_days(toelichting: &str) -> HashSet<&'static str> {
    let lower = toelichting.to_lowercase();
    DAY_NAMES
        .iter()
        .filter(|d| {
            lower.match_indices(**d).any(|(i, _)| {
                let before_ok = i == 0 || !lower.as_bytes()[i - 1].is_ascii_alphabetic();
                let mut after = i + d.len();
                // Allow one trailing 's' (the "-s" adverbial suffix).
                if lower.as_bytes().get(after) == Some(&b's') {
                    after += 1;
                }
                let after_ok = after >= lower.len() || !lower.as_bytes()[after].is_ascii_alphabetic();
                before_ok && after_ok
            })
        })
        .copied()
        .collect()
}

/// Two different series turning at the same dienstregelpunt on the same
/// track need at least MIN_TRACK_GAP_MINUTES of clearance between one
/// vacating and the next arriving - e.g. a track occupied from minute 8 to
/// 15 means no other Kering may occupy that same track again until minute
/// 17 (15 + 1 minute's clearance + 1), and none may still be there as late
/// as minute 7 (8 - 1 minute's clearance - 1) either. A Kering's occupation
/// windows account for an empty via-route (see kering_track_occupations),
/// so a train that vacates its arrival track for a headshunt move doesn't
/// falsely conflict with another turnaround that only uses that track while
/// the first train is away. Also skipped if both sides name specific,
/// non-overlapping days (e.g. one Kering only runs "Vrijdag", the other
/// only "Zaterdag & Zondag") - they never actually run on the same day, so
/// there's nothing to conflict about even though the minute patterns
/// overlap.
fn check_kering_track_occupation_conflict(vsm: &Vsm, findings: &mut Vec<Finding>) {
    let Some(reizigersdienst) = &vsm.reizigersdienst else {
        return;
    };

    // (dienstregelpunt, spoor) -> (serie, start, end, toelichting) occupations.
    // Entries with no arrival track are skipped; that's already reported
    // separately by check_kering_missing_spoor.
    let mut by_drp_track: HashMap<(String, String), Vec<(&str, i32, i32, &str)>> = HashMap::new();
    for (idx, r) in reizigersdienst.iter().enumerate() {
        if r.actie_soort != "Keren" {
            continue;
        }
        if r.op_van.spoor.as_deref().unwrap_or("").trim().is_empty() {
            continue;
        }
        let drp = r.op_van.dienstregelpunt.to_uppercase();
        let serie = r.op_van.treinserie.beginnummer.as_str();
        let toelichting = r.toelichting.as_deref().unwrap_or("");
        for occ in kering_track_occupations(reizigersdienst, idx) {
            let entry = by_drp_track.entry((drp.clone(), occ.spoor)).or_default();
            for (start, end) in occ.windows {
                entry.push((serie, start, end, toelichting));
            }
        }
    }

    let mut keys: Vec<_> = by_drp_track.keys().cloned().collect();
    keys.sort();
    for key in keys {
        let entries = &by_drp_track[&key];
        let (drp, spoor) = &key;
        for i in 0..entries.len() {
            for j in (i + 1)..entries.len() {
                let (sa, a_start, a_end, toel_a) = entries[i];
                let (sb, b_start, b_end, toel_b) = entries[j];
                // Repeats of the same series' own turnaround at this track
                // aren't a conflict with themselves.
                if sa == sb {
                    continue;
                }
                // Both sides name specific day(s) and they don't overlap -
                // these Kering entries never actually run on the same day.
                let days_a = toelichting_days(toel_a);
                let days_b = toelichting_days(toel_b);
                if !days_a.is_empty() && !days_b.is_empty() && days_a.is_disjoint(&days_b) {
                    continue;
                }
                if occupations_conflict(a_start, a_end, b_start, b_end) {
                    findings.push(Finding::error(format!(
                        "Kering-conflict op spoor {} bij {}: serie {} bezet minuut {:02}-{:02}, serie {} bezet minuut {:02}-{:02} - minder dan {} minuten tussenruimte.",
                        spoor,
                        drp,
                        sa,
                        a_start,
                        a_end,
                        sb,
                        b_start,
                        b_end,
                        MIN_TRACK_GAP_MINUTES
                    )));
                }
            }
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
