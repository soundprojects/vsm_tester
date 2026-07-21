mod checks;
mod models;
mod report;

use models::Vsm;
use report::VsmReportEntry;
use std::path::{Path, PathBuf};

fn main() {
    let vsms_dir = PathBuf::from("vsms");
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
                println!("{}: {} bevinding(en)", source_file, findings.len());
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

    let output_path = Path::new("vsm_report.pdf");
    match report::generate_report(&entries, output_path) {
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
}

fn load_vsm(path: &Path) -> Result<Vsm, String> {
    let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    serde_json::from_str::<Vsm>(content).map_err(|e| e.to_string())
}
