mod checks;
mod excel;
mod extension;
mod models;
mod report;

use models::Vsm;
use report::VsmReportEntry;
use std::path::{Path, PathBuf};

/// Usage: vsm_tester [map met VSM's] [rapport.pdf]
///
/// The same findings are written next to the PDF as .xlsx.
fn main() {
    let mut args = std::env::args().skip(1);
    let vsms_dir = PathBuf::from(args.next().unwrap_or_else(|| "vsms".into()));
    let output_path = PathBuf::from(args.next().unwrap_or_else(|| "vsm_report.pdf".into()));
    if !vsms_dir.is_dir() {
        eprintln!(
            "Map '{}' bestaat niet. Maak de map aan en plaats er VSM .json bestanden in.",
            vsms_dir.display()
        );
        std::process::exit(1);
    }

    let mut json_files: Vec<PathBuf> = match std::fs::read_dir(&vsms_dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|ext| ext == "json").unwrap_or(false))
            // The index of the archive, not a VSM.
            .filter(|p| p.file_name().map(|n| n != "results_log.json").unwrap_or(true))
            .collect(),
        Err(e) => {
            eprintln!("Kon map '{}' niet lezen: {}", vsms_dir.display(), e);
            std::process::exit(1);
        }
    };
    json_files.sort();

    if json_files.is_empty() {
        eprintln!("Geen .json bestanden gevonden in '{}'.", vsms_dir.display());
        std::process::exit(1);
    }

    let mut entries = Vec::new();
    let mut parse_failures = Vec::new();

    for path in &json_files {
        match load_vsm(path) {
            Ok(vsm) => {
                let findings = checks::run_all_checks(&vsm);
                let source_file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                entries.push(VsmReportEntry {
                    source_file,
                    vsm,
                    findings,
                });
            }
            Err(e) => {
                eprintln!("Kon '{}' niet verwerken: {}", path.display(), e);
                parse_failures.push((path.clone(), e));
            }
        }
    }

    if entries.is_empty() {
        eprintln!("Geen enkele VSM kon worden verwerkt - geen rapport gegenereerd.");
        std::process::exit(1);
    }

    // Checks that need more than one VSM at a time.
    let vsms: Vec<&Vsm> = entries.iter().map(|e| &e.vsm).collect();
    let extension_findings = extension::check_extensions(&vsms);
    for (i, finding) in extension_findings {
        entries[i].findings.push(finding);
    }
    for entry in &entries {
        println!("{}: {} bevinding(en)", entry.source_file, entry.findings.len());
    }

    match report::generate_report(&entries, &output_path) {
        Ok(()) => println!(
            "Rapport geschreven naar {} ({} VSM('s) verwerkt, {} mislukt).",
            output_path.display(),
            entries.len(),
            parse_failures.len()
        ),
        Err(e) => {
            eprintln!("Kon PDF rapport niet schrijven: {}", e);
            std::process::exit(1);
        }
    }

    let excel_path = output_path.with_extension("xlsx");
    match excel::write_workbook(&entries, &excel_path) {
        Ok(()) => println!("Excel geschreven naar {}.", excel_path.display()),
        Err(e) => {
            eprintln!("Kon Excel-bestand niet schrijven: {}", e);
            std::process::exit(1);
        }
    }
}

fn load_vsm(path: &Path) -> Result<Vsm, String> {
    let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    serde_json::from_str::<Vsm>(content).map_err(|e| e.to_string())
}
