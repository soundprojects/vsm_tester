//! Checks that look at two VSMs together: is the full measure an extension
//! of its "Degraderen Baanvak" version?
//!
//! Measure x.xx1 (stremming code DBV) is the degraded, first version of
//! x.xx0: same stretch, same blocked track, lighter measures. The control
//! room starts with the degraded one and scales up to the full one, so
//! everything already done must still hold there. The full measure may do
//! more; it may not run a cancelled train again, or turn it somewhere else.
//!
//! Not a finding: a series that "Blijft Rijden" in the degraded version and
//! is cancelled in the full one. That is what scaling up means.

use crate::checks::{Finding, Severity};
use crate::models::{Reizigersdienst, Treinwijzigingen, Vsm};
use std::collections::BTreeSet;

fn finding(severity: Severity, message: String) -> Finding {
    Finding {
        check: "Volledige VSM is geen uitbreiding",
        severity,
        message,
    }
}

fn is_degraded(vsm: &Vsm) -> bool {
    vsm.stremming
        .as_ref()
        .is_some_and(|s| s.code.eq_ignore_ascii_case("DBV"))
}

/// "07.011" -> "07.010".
fn full_measure_number(maatregel: &str) -> Option<String> {
    maatregel.trim().strip_suffix('1').map(|m| format!("{m}0"))
}

fn days(vsm: &Vsm) -> BTreeSet<i64> {
    vsm.periode_geldig.iter().map(|p| p.dagnummer).collect()
}

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Case, spacing and punctuation do not make a different description.
fn plain(s: Option<&str>) -> String {
    s.unwrap_or("")
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// "8/38" and "38/08" are the same pattern.
fn minutes(s: Option<&str>) -> Vec<i32> {
    let mut m: Vec<i32> = s
        .unwrap_or("")
        .split('/')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    m.sort_unstable();
    m
}

fn track(s: Option<&str>) -> String {
    s.unwrap_or("").trim().to_uppercase()
}

fn is_both_ways(w: &Treinwijzigingen) -> bool {
    w.richting.as_deref().is_some_and(|r| same(r, "v.v."))
}

fn stretch(w: &Treinwijzigingen) -> String {
    let vv = if is_both_ways(w) { " v.v." } else { "" };
    format!("{}-{}{}", w.op_dienstregelpunt, w.naar_dienstregelpunt, vv)
}

/// The directions a cancellation covers, as (from, to).
fn directions(w: &Treinwijzigingen) -> Vec<(String, String)> {
    let a = w.op_dienstregelpunt.trim().to_uppercase();
    let b = w.naar_dienstregelpunt.trim().to_uppercase();
    if is_both_ways(w) {
        vec![(a.clone(), b.clone()), (b, a)]
    } else {
        vec![(a, b)]
    }
}

fn cancellations(vsm: &Vsm) -> impl Iterator<Item = &Treinwijzigingen> {
    vsm.treinwijzigingen
        .iter()
        .flatten()
        .filter(|w| w.actiesoort == "Opheffen")
}

fn actions<'a>(vsm: &'a Vsm, soort: &'a str) -> impl Iterator<Item = &'a Reizigersdienst> {
    vsm.reizigersdienst
        .iter()
        .flatten()
        .filter(move |r| r.actie_soort == soort)
}

fn label(vsm: &Vsm) -> String {
    format!("{} ({})", vsm.maatregel.trim(), vsm.id)
}

/// Findings per VSM, by its index in `vsms`. They are filed under the
/// degraded VSM and name the full one.
pub fn check_extensions(vsms: &[&Vsm]) -> Vec<(usize, Finding)> {
    let mut out = Vec::new();
    for (i, degraded) in vsms.iter().enumerate() {
        if !is_degraded(degraded) {
            continue;
        }
        let Some(number) = full_measure_number(&degraded.maatregel) else {
            continue;
        };
        let own_days = days(degraded);
        let full: Vec<&&Vsm> = vsms
            .iter()
            .filter(|v| {
                same(&v.maatregel, &number)
                    && plain(v.tijdvak.as_deref()) == plain(degraded.tijdvak.as_deref())
                    && !days(v).is_disjoint(&own_days)
            })
            .collect();

        let covered: BTreeSet<i64> = full.iter().flat_map(|v| days(v)).collect();
        let missing: Vec<String> = own_days
            .difference(&covered)
            .map(|d| d.to_string())
            .collect();
        if !missing.is_empty() {
            out.push((
                i,
                finding(
                    Severity::Warning,
                    format!(
                        "Uitbreiding: geen volledige versie {} gevonden voor dag(en) {} in tijdvak '{}'.",
                        number,
                        missing.join(", "),
                        degraded.tijdvak.as_deref().unwrap_or("")
                    ),
                ),
            ));
        }
        for v in full {
            out.extend(compare(degraded, v).into_iter().map(|f| (i, f)));
        }
    }
    out
}

fn compare(degraded: &Vsm, full: &Vsm) -> Vec<Finding> {
    let mut out = Vec::new();
    let name = label(full);

    if plain(degraded.situatie_omschrijving.as_deref())
        != plain(full.situatie_omschrijving.as_deref())
    {
        out.push(finding(
            Severity::Warning,
            format!(
                "Uitbreiding: volledige versie {} heeft een andere situatieomschrijving: '{}'.",
                name,
                full.situatie_omschrijving.as_deref().unwrap_or("").trim()
            ),
        ));
    }

    for w in cancellations(degraded) {
        let serie = &w.treinserie.beginnummer;
        let there: Vec<&Treinwijzigingen> = cancellations(full)
            .filter(|x| same(&x.treinserie.beginnummer, serie))
            .collect();
        if there.is_empty() {
            out.push(finding(
                Severity::Error,
                format!(
                    "Uitbreiding: serie {} is hier opgeheven ({}), maar in de volledige versie {} niet.",
                    serie, stretch(w), name
                ),
            ));
            continue;
        }
        let covered: Vec<_> = there.iter().flat_map(|x| directions(x)).collect();
        if !directions(w).iter().all(|d| covered.contains(d)) {
            let list: Vec<String> = there.iter().map(|x| stretch(x)).collect();
            out.push(finding(
                Severity::Warning,
                format!(
                    "Uitbreiding: serie {} is hier opgeheven {}, in de volledige versie {} over een ander traject: {}. Controleer of dat het traject van hier omvat.",
                    serie, stretch(w), name, list.join(", ")
                ),
            ));
        }
    }

    for k in actions(degraded, "Keren") {
        let serie = &k.op_van.treinserie.beginnummer;
        let drp = &k.op_van.dienstregelpunt;
        let there: Vec<&Reizigersdienst> = actions(full, "Keren")
            .filter(|x| same(&x.op_van.treinserie.beginnummer, serie))
            .collect();
        let here: Vec<&&Reizigersdienst> = there
            .iter()
            .filter(|x| same(&x.op_van.dienstregelpunt, drp))
            .collect();

        if here.is_empty() {
            let detail = if there.is_empty() {
                "daar keert deze serie nergens".to_string()
            } else {
                let places: BTreeSet<&str> = there
                    .iter()
                    .map(|x| x.op_van.dienstregelpunt.as_str())
                    .collect();
                format!(
                    "daar keert deze serie bij {}",
                    places.into_iter().collect::<Vec<_>>().join(", ")
                )
            };
            out.push(finding(
                Severity::Warning,
                format!(
                    "Uitbreiding: serie {} keert hier bij {}, maar in de volledige versie {} niet: {}.",
                    serie, drp, name, detail
                ),
            ));
            continue;
        }

        let pattern = |r: &Reizigersdienst| {
            (
                minutes(r.op_van.bup_tijd.as_deref()),
                track(r.op_van.spoor.as_deref()),
                minutes(r.naar.bup_tijd.as_deref()),
                track(r.naar.spoor.as_deref()),
            )
        };
        if !here.iter().any(|x| pattern(x) == pattern(k)) {
            let show = |r: &Reizigersdienst| {
                format!(
                    "aankomst {} spoor {}, vertrek {} spoor {}",
                    r.op_van.bup_tijd.as_deref().unwrap_or("?"),
                    r.op_van.spoor.as_deref().unwrap_or("?"),
                    r.naar.bup_tijd.as_deref().unwrap_or("?"),
                    r.naar.spoor.as_deref().unwrap_or("?")
                )
            };
            let list: Vec<String> = here.iter().map(|x| show(x)).collect();
            out.push(finding(
                Severity::Warning,
                format!(
                    "Uitbreiding: kering van serie {} bij {} is hier {}, maar in de volledige versie {}: {}.",
                    serie, drp, show(k), name, list.join("; ")
                ),
            ));
        }
    }

    // Less weighty: a train that is cancelled or turned in the full version
    // no longer needs its track change.
    for s in actions(degraded, "Spoorwijziging") {
        let serie = &s.op_van.treinserie.beginnummer;
        let drp = &s.op_van.dienstregelpunt;
        let spoor = track(s.op_van.spoor.as_deref());
        let other: BTreeSet<String> = actions(full, "Spoorwijziging")
            .filter(|x| {
                same(&x.op_van.treinserie.beginnummer, serie) && same(&x.op_van.dienstregelpunt, drp)
            })
            .map(|x| track(x.op_van.spoor.as_deref()))
            .collect();
        if !other.is_empty() && !other.contains(&spoor) {
            out.push(finding(
                Severity::Info,
                format!(
                    "Uitbreiding: serie {} gaat hier bij {} naar spoor {}, in de volledige versie {} naar spoor {}.",
                    serie,
                    drp,
                    spoor,
                    name,
                    other.into_iter().collect::<Vec<_>>().join("/")
                ),
            ));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn vsm(id: &str, maatregel: &str, code: &str, dagen: &[i64], wijz: Value, reiz: Value) -> Vsm {
        let periode: Vec<Value> = dagen
            .iter()
            .map(|d| json!({"dagnummer": d, "starttijd": "00:00:00", "eindtijd": "23:59:00"}))
            .collect();
        serde_json::from_value(json!({
            "id": id, "maatregel": maatregel, "tijdvak": "Standaard",
            "periodeGeldig": periode,
            "stremming": {"code": code, "naam": ""},
            "situatieOmschrijving": "Rechterspoor A - B is versperd",
            "treinwijzigingen": wijz, "reizigersdienst": reiz
        }))
        .unwrap()
    }

    fn cancel(serie: &str, a: &str, b: &str, vv: bool) -> Value {
        json!({"treinserie": {"beginnummer": serie}, "actiesoort": "Opheffen",
               "opDienstregelpunt": a, "naarDienstregelpunt": b,
               "richting": if vv { Some("v.v.") } else { None }})
    }

    fn turn(serie: &str, drp: &str, arr: &str, dep: &str, spoor: &str) -> Value {
        json!({"actieSoort": "Keren", "volgnummer": 1,
               "opVan": {"dienstregelpunt": drp, "treinserie": {"beginnummer": serie}, "bupTijd": arr, "spoor": spoor},
               "naar": {"treinserie": {"beginnummer": serie}, "bupTijd": dep, "spoor": spoor}})
    }

    fn run(d: &Vsm, f: &[&Vsm]) -> Vec<(Severity, String)> {
        let mut all = vec![d];
        all.extend(f);
        check_extensions(&all)
            .into_iter()
            .map(|(i, x)| {
                assert_eq!(i, 0);
                (x.severity, x.message)
            })
            .collect()
    }

    #[test]
    fn an_extension_has_no_findings() {
        let d = vsm("1", "07.011", "DBV", &[1], json!([cancel("8300", "Asd", "Hfd", true)]),
            json!([turn("8300", "Hfd", "4/34", "23/53", "2")]));
        // Swapped ends, one line per direction, minutes padded: all the same.
        let f = vsm("2", "07.010", "PBS", &[1, 2],
            json!([cancel("8300", "Hfd", "Asd", false), cancel("8300", "Asd", "Hfd", false), cancel("9100", "Asd", "Shl", true)]),
            json!([turn("8300", "Hfd", "34/04", "53/23", "2")]));
        assert!(run(&d, &[&f]).is_empty());
    }

    #[test]
    fn a_cancelled_series_must_stay_cancelled() {
        let d = vsm("1", "11.011", "DBV", &[6], json!([cancel("7300", "Asd", "Asb", true)]), json!([]));
        let f = vsm("2", "11.010", "PBS", &[6], json!([]), json!([]));
        let r = run(&d, &[&f]);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0, Severity::Error);
    }

    #[test]
    fn one_direction_does_not_cover_both() {
        let d = vsm("1", "11.011", "DBV", &[6], json!([cancel("7300", "Asd", "Asb", true)]), json!([]));
        let f = vsm("2", "11.010", "PBS", &[6], json!([cancel("7300", "Asd", "Asb", false)]), json!([]));
        assert_eq!(run(&d, &[&f])[0].0, Severity::Warning);
    }

    #[test]
    fn a_turnaround_elsewhere_or_at_other_times_is_reported() {
        let d = vsm("1", "07.011", "DBV", &[1], json!([]), json!([turn("8300", "Hfd", "04/34", "23/53", "2")]));
        let f = vsm("2", "07.010", "PBS", &[1], json!([]), json!([turn("8300", "Shl", "04/34", "23/53", "2")]));
        assert!(run(&d, &[&f])[0].1.contains("daar keert deze serie bij Shl"));
        let f = vsm("2", "07.010", "PBS", &[1], json!([]), json!([turn("8300", "Hfd", "04/34", "23/53", "1")]));
        assert!(run(&d, &[&f])[0].1.contains("aankomst 04/34 spoor 1"));
    }

    #[test]
    fn a_day_without_a_full_version_is_reported() {
        let d = vsm("1", "07.011", "DBV", &[1, 7], json!([]), json!([]));
        let f = vsm("2", "07.010", "PBS", &[1], json!([]), json!([]));
        let r = run(&d, &[&f]);
        assert_eq!(r.len(), 1);
        assert!(r[0].1.contains("dag(en) 7"));
    }

    #[test]
    fn other_types_are_left_alone() {
        let d = vsm("1", "07.011", "PBS", &[1], json!([]), json!([]));
        assert!(run(&d, &[]).is_empty());
    }
}
