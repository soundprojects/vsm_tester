use crate::checks::{Finding, Severity};
use crate::models::Vsm;
use printpdf::{BuiltinFont, IndirectFontRef, Mm, PdfDocument, PdfDocumentReference, PdfLayerReference};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const PAGE_WIDTH: f32 = 210.0;
const PAGE_HEIGHT: f32 = 297.0;
const MARGIN: f32 = 18.0;
const LINE_HEIGHT: f32 = 5.2;
const BODY_SIZE: f32 = 10.0;
const WRAP_CHARS: usize = 100;
const COMPACT_LINE_HEIGHT: f32 = 3.4;
const COMPACT_SIZE: f32 = 7.0;

pub struct VsmReportEntry {
    pub source_file: String,
    pub vsm: Vsm,
    pub findings: Vec<Finding>,
}

struct Fonts {
    regular: IndirectFontRef,
    bold: IndirectFontRef,
}

/// Tracks the current write position and swaps to a fresh page whenever
/// content would run past the bottom margin.
struct Cursor<'a> {
    doc: &'a PdfDocumentReference,
    layer: PdfLayerReference,
    y: f32,
}

impl<'a> Cursor<'a> {
    fn new(doc: &'a PdfDocumentReference, layer: PdfLayerReference) -> Self {
        Cursor {
            doc,
            layer,
            y: PAGE_HEIGHT - MARGIN,
        }
    }

    fn ensure_space(&mut self, needed: f32) {
        if self.y - needed < MARGIN {
            let (page, layer_idx) = self.doc.add_page(Mm(PAGE_WIDTH), Mm(PAGE_HEIGHT), "Layer 1");
            self.layer = self.doc.get_page(page).get_layer(layer_idx);
            self.y = PAGE_HEIGHT - MARGIN;
        }
    }

    fn text(&mut self, text: &str, size: f32, font: &IndirectFontRef) {
        self.ensure_space(LINE_HEIGHT);
        self.layer
            .use_text(text, size, Mm(MARGIN), Mm(self.y), font);
        self.y -= LINE_HEIGHT;
    }

    fn wrapped_text(&mut self, text: &str, size: f32, font: &IndirectFontRef, indent: f32) {
        // WRAP_CHARS is calibrated for BODY_SIZE; scale down for larger fonts
        // so headings (e.g. long VSM titles) wrap before running off the page.
        let max_chars = ((WRAP_CHARS as f32) * (BODY_SIZE / size)) as usize;
        for line in wrap_text(text, max_chars.max(20)) {
            self.ensure_space(LINE_HEIGHT);
            self.layer
                .use_text(&line, size, Mm(MARGIN + indent), Mm(self.y), font);
            self.y -= LINE_HEIGHT;
        }
    }

    /// Tight single-line entries for the pass-list appendix - small font,
    /// small line height, so hundreds of clean VSMs can be skimmed on a
    /// handful of pages instead of one page each.
    fn compact_text(&mut self, text: &str, font: &IndirectFontRef) {
        let max_chars = ((WRAP_CHARS as f32) * (BODY_SIZE / COMPACT_SIZE)) as usize;
        let mut line = text.to_string();
        if line.chars().count() > max_chars {
            line = line.chars().take(max_chars.saturating_sub(1)).collect();
            line.push('\u{2026}');
        }
        self.ensure_space(COMPACT_LINE_HEIGHT);
        self.layer
            .use_text(&line, COMPACT_SIZE, Mm(MARGIN), Mm(self.y), font);
        self.y -= COMPACT_LINE_HEIGHT;
    }

    fn gap(&mut self, amount: f32) {
        self.y -= amount;
    }
}

fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.len() + 1 + word.len() > max_chars {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn severity_label(s: Severity) -> &'static str {
    match s {
        Severity::Error => "FOUT",
        Severity::Warning => "WAARSCHUWING",
        Severity::Info => "INFO",
    }
}

fn weekday_name(dagnummer: i64) -> &'static str {
    match dagnummer {
        1 => "maandag",
        2 => "dinsdag",
        3 => "woensdag",
        4 => "donderdag",
        5 => "vrijdag",
        6 => "zaterdag",
        7 => "zondag",
        _ => "?",
    }
}

pub fn days_of_week_summary(vsm: &Vsm) -> String {
    if vsm.periode_geldig.is_empty() {
        return "(niet opgegeven)".to_string();
    }
    let mut days: Vec<i64> = vsm.periode_geldig.iter().map(|p| p.dagnummer).collect();
    days.sort_unstable();
    days.dedup();
    days.iter()
        .map(|d| weekday_name(*d))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn generate_report(entries: &[VsmReportEntry], output_path: &Path) -> Result<(), String> {
    let (doc, page1, layer1) = PdfDocument::new(
        "VSM Tester - Bevindingenrapport",
        Mm(PAGE_WIDTH),
        Mm(PAGE_HEIGHT),
        "Layer 1",
    );
    let layer = doc.get_page(page1).get_layer(layer1);

    let fonts = Fonts {
        regular: doc
            .add_builtin_font(BuiltinFont::Helvetica)
            .map_err(|e| e.to_string())?,
        bold: doc
            .add_builtin_font(BuiltinFont::HelveticaBold)
            .map_err(|e| e.to_string())?,
    };

    let mut cursor = Cursor::new(&doc, layer);

    cursor.text("VSM Tester - Bevindingenrapport", 20.0, &fonts.bold);
    cursor.gap(2.0);
    let total_errors: usize = entries
        .iter()
        .flat_map(|e| &e.findings)
        .filter(|f| f.severity == Severity::Error)
        .count();
    let total_warnings: usize = entries
        .iter()
        .flat_map(|e| &e.findings)
        .filter(|f| f.severity == Severity::Warning)
        .count();
    let (with_findings, without_findings): (Vec<&VsmReportEntry>, Vec<&VsmReportEntry>) =
        entries.iter().partition(|e| !e.findings.is_empty());

    cursor.text(
        &format!(
            "{} VSM's gecontroleerd - {} fout(en), {} waarschuwing(en) in totaal - {} zonder bevindingen (zie lijst achterin).",
            entries.len(),
            total_errors,
            total_warnings,
            without_findings.len()
        ),
        BODY_SIZE,
        &fonts.regular,
    );
    cursor.gap(6.0);

    for entry in &with_findings {
        render_entry(&mut cursor, &fonts, entry);
        cursor.gap(8.0);
    }

    if !without_findings.is_empty() {
        cursor.ensure_space(LINE_HEIGHT * 4.0);
        cursor.gap(4.0);
        cursor.text(
            &format!(
                "VSM's zonder bevindingen ({}):",
                without_findings.len()
            ),
            13.0,
            &fonts.bold,
        );
        cursor.gap(2.0);
        for entry in &without_findings {
            let vsm = &entry.vsm;
            let line = format!(
                "{}  |  {}  |  {}  ({})",
                vsm.id,
                vsm.maatregel,
                vsm.situatie_omschrijving.as_deref().unwrap_or(""),
                entry.source_file
            );
            cursor.compact_text(&line, &fonts.regular);
        }
    }

    doc.save(&mut BufWriter::new(
        File::create(output_path).map_err(|e| e.to_string())?,
    ))
    .map_err(|e| e.to_string())?;

    Ok(())
}

fn render_entry(cursor: &mut Cursor, fonts: &Fonts, entry: &VsmReportEntry) {
    let vsm = &entry.vsm;

    cursor.ensure_space(LINE_HEIGHT * 6.0);
    cursor.wrapped_text(
        &format!(
            "{}  (bestand: {})",
            vsm.situatie_omschrijving.as_deref().unwrap_or(&vsm.id),
            entry.source_file
        ),
        13.0,
        &fonts.bold,
        0.0,
    );
    cursor.text(&format!("ID: {}", vsm.id), BODY_SIZE, &fonts.regular);
    cursor.text(
        &format!("Maatregel: {}", vsm.maatregel),
        BODY_SIZE,
        &fonts.regular,
    );
    cursor.text(
        &format!("Geldige dagen: {}", days_of_week_summary(vsm)),
        BODY_SIZE,
        &fonts.regular,
    );
    if let Some(vanaf) = &vsm.geldigheid_vanaf {
        cursor.text(&format!("Geldig vanaf: {}", vanaf), BODY_SIZE, &fonts.regular);
    }
    cursor.gap(2.0);

    cursor.text(
        &format!("{} bevinding(en):", entry.findings.len()),
        BODY_SIZE,
        &fonts.bold,
    );
    for finding in &entry.findings {
        cursor.ensure_space(LINE_HEIGHT * 1.2);
        let label = format!("[{}]", severity_label(finding.severity));
        cursor.wrapped_text(
            &format!("{} {}", label, finding.message),
            9.5,
            &fonts.regular,
            4.0,
        );
    }
}
