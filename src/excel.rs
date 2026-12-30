//! The findings as a workbook: one row per finding to filter on, one row per
//! VSM, and the totals per check.

use crate::checks::Severity;
use crate::report::{days_of_week_summary, severity_label, VsmReportEntry};
use rust_xlsxwriter::{Color, ExcelDateTime, Format, FormatAlign, Workbook, Worksheet, XlsxError};
use std::collections::BTreeMap;
use std::path::Path;

const SEVERITIES: [Severity; 3] = [Severity::Error, Severity::Warning, Severity::Info];

struct Formats {
    title: Format,
    header: Format,
    text: Format,
    wrap: Format,
    date: Format,
    bold: Format,
    severity: [Format; 3],
}

impl Formats {
    fn new() -> Self {
        let text = Format::new().set_align(FormatAlign::Top);
        let fill = |c: u32| text.clone().set_background_color(Color::RGB(c));
        Formats {
            title: Format::new().set_bold().set_font_size(16),
            header: Format::new()
                .set_bold()
                .set_font_color(Color::White)
                .set_background_color(Color::RGB(0x37474F)),
            wrap: text.clone().set_text_wrap(),
            date: text.clone().set_num_format("dd-mm-yyyy"),
            bold: Format::new().set_bold(),
            severity: [fill(0xF8CBAD), fill(0xFFE699), fill(0xDDEBF7)],
            text,
        }
    }

    fn severity(&self, s: Severity) -> &Format {
        &self.severity[SEVERITIES.iter().position(|x| *x == s).unwrap_or(2)]
    }
}

fn count(entry: &VsmReportEntry, severity: Severity) -> u32 {
    entry.findings.iter().filter(|f| f.severity == severity).count() as u32
}

/// Header row with column widths, frozen and with a filter.
fn header(
    sheet: &mut Worksheet,
    formats: &Formats,
    columns: &[(&str, f64)],
    rows: usize,
) -> Result<(), XlsxError> {
    for (col, (name, width)) in columns.iter().enumerate() {
        let col = col as u16;
        sheet.write_with_format(0, col, *name, &formats.header)?;
        sheet.set_column_width(col, *width)?;
    }
    sheet.set_freeze_panes(1, 0)?;
    sheet.autofilter(0, 0, rows as u32, columns.len() as u16 - 1)?;
    Ok(())
}

/// The id as a number, so that it sorts as one.
fn write_id(sheet: &mut Worksheet, row: u32, col: u16, id: &str, f: &Format) -> Result<(), XlsxError> {
    match id.trim().parse::<u32>() {
        Ok(n) => sheet.write_with_format(row, col, n, f)?,
        Err(_) => sheet.write_with_format(row, col, id, f)?,
    };
    Ok(())
}

/// "2026-12-13T00:00:00Z" as a date; anything else as it is.
fn write_date(sheet: &mut Worksheet, row: u32, col: u16, value: &str, f: &Formats) -> Result<(), XlsxError> {
    match value.get(..10).map(ExcelDateTime::parse_from_str) {
        Some(Ok(date)) => sheet.write_with_format(row, col, &date, &f.date)?,
        _ => sheet.write_with_format(row, col, value, &f.text)?,
    };
    Ok(())
}

pub fn write_workbook(entries: &[VsmReportEntry], path: &Path) -> Result<(), String> {
    build(entries, path).map_err(|e| e.to_string())
}

fn build(entries: &[VsmReportEntry], path: &Path) -> Result<(), XlsxError> {
    let mut workbook = Workbook::new();
    let formats = Formats::new();
    write_summary(workbook.add_worksheet(), &formats, entries)?;
    write_findings(workbook.add_worksheet(), &formats, entries)?;
    write_vsms(workbook.add_worksheet(), &formats, entries)?;
    workbook.save(path)?;
    Ok(())
}

fn write_summary(sheet: &mut Worksheet, f: &Formats, entries: &[VsmReportEntry]) -> Result<(), XlsxError> {
    sheet.set_name("Samenvatting")?;
    sheet.write_with_format(0, 0, "VSM Tester - Bevindingen", &f.title)?;
    let clean = entries.iter().filter(|e| e.findings.is_empty()).count();
    sheet.write(2, 0, "VSM's gecontroleerd")?;
    sheet.write(2, 1, entries.len() as u32)?;
    sheet.write(3, 0, "VSM's zonder bevindingen")?;
    sheet.write(3, 1, clean as u32)?;

    let mut per_check: BTreeMap<&str, [u32; 3]> = BTreeMap::new();
    for finding in entries.iter().flat_map(|e| &e.findings) {
        let counts = per_check.entry(finding.check).or_default();
        for (n, s) in counts.iter_mut().zip(SEVERITIES) {
            *n += u32::from(finding.severity == s);
        }
    }
    let mut checks: Vec<(&str, [u32; 3])> = per_check.into_iter().collect();
    checks.sort_by_key(|(_, n)| std::cmp::Reverse(n.iter().sum::<u32>()));

    for (col, name) in ["Controle", "Fout", "Waarschuwing", "Info", "Totaal"].iter().enumerate() {
        sheet.write_with_format(5, col as u16, *name, &f.header)?;
    }
    let mut row = 6;
    let mut totals = [0; 3];
    for (name, counts) in &checks {
        sheet.write(row, 0, *name)?;
        for (i, n) in counts.iter().enumerate() {
            sheet.write(row, i as u16 + 1, *n)?;
            totals[i] += n;
        }
        sheet.write(row, 4, counts.iter().sum::<u32>())?;
        row += 1;
    }
    sheet.write_with_format(row, 0, "Totaal", &f.bold)?;
    for (i, n) in totals.iter().enumerate() {
        sheet.write_with_format(row, i as u16 + 1, *n, &f.bold)?;
    }
    sheet.write_with_format(row, 4, totals.iter().sum::<u32>(), &f.bold)?;
    sheet.set_column_width(0, 44)?;
    sheet.set_column_range_width(1, 4, 14)?;
    Ok(())
}

fn write_findings(sheet: &mut Worksheet, f: &Formats, entries: &[VsmReportEntry]) -> Result<(), XlsxError> {
    sheet.set_name("Bevindingen")?;
    let total = entries.iter().map(|e| e.findings.len()).sum();
    header(
        sheet,
        f,
        &[
            ("Ernst", 15.0),
            ("Maatregel", 13.0),
            ("ID", 9.0),
            ("Controle", 38.0),
            ("Bevinding", 90.0),
            ("Situatie", 60.0),
            ("Dagen", 30.0),
            ("Tijdvak", 18.0),
            ("Stremming", 11.0),
            ("Geldig vanaf", 13.0),
            ("Bestand", 24.0),
        ],
        total,
    )?;
    let mut row = 1;
    for entry in entries {
        let vsm = &entry.vsm;
        for finding in &entry.findings {
            sheet.write_with_format(row, 0, severity_label(finding.severity), f.severity(finding.severity))?;
            sheet.write_with_format(row, 1, vsm.maatregel.trim(), &f.text)?;
            write_id(sheet, row, 2, &vsm.id, &f.text)?;
            sheet.write_with_format(row, 3, finding.check, &f.text)?;
            sheet.write_with_format(row, 4, &finding.message, &f.wrap)?;
            write_vsm_columns(sheet, f, row, 5, entry)?;
            row += 1;
        }
    }
    Ok(())
}

/// Situatie, dagen, tijdvak, stremming, geldig vanaf, bestand.
fn write_vsm_columns(
    sheet: &mut Worksheet,
    f: &Formats,
    row: u32,
    col: u16,
    entry: &VsmReportEntry,
) -> Result<(), XlsxError> {
    let vsm = &entry.vsm;
    let situatie = vsm.situatie_omschrijving.as_deref().unwrap_or("").trim();
    let code = vsm.stremming.as_ref().map_or("", |s| s.code.as_str());
    sheet.write_with_format(row, col, situatie, &f.wrap)?;
    sheet.write_with_format(row, col + 1, days_of_week_summary(vsm), &f.wrap)?;
    sheet.write_with_format(row, col + 2, vsm.tijdvak.as_deref().unwrap_or(""), &f.text)?;
    sheet.write_with_format(row, col + 3, code, &f.text)?;
    write_date(sheet, row, col + 4, vsm.geldigheid_vanaf.as_deref().unwrap_or(""), f)?;
    sheet.write_with_format(row, col + 5, &entry.source_file, &f.text)?;
    Ok(())
}

fn write_vsms(sheet: &mut Worksheet, f: &Formats, entries: &[VsmReportEntry]) -> Result<(), XlsxError> {
    sheet.set_name("VSM's")?;
    header(
        sheet,
        f,
        &[
            ("Maatregel", 13.0),
            ("ID", 9.0),
            ("Fout", 8.0),
            ("Waarschuwing", 15.0),
            ("Info", 8.0),
            ("Situatie", 60.0),
            ("Dagen", 30.0),
            ("Tijdvak", 18.0),
            ("Stremming", 11.0),
            ("Geldig vanaf", 13.0),
            ("Bestand", 24.0),
        ],
        entries.len(),
    )?;
    for (i, entry) in entries.iter().enumerate() {
        let row = i as u32 + 1;
        sheet.write_with_format(row, 0, entry.vsm.maatregel.trim(), &f.text)?;
        write_id(sheet, row, 1, &entry.vsm.id, &f.text)?;
        for (n, severity) in SEVERITIES.iter().enumerate() {
            sheet.write_with_format(row, n as u16 + 2, count(entry, *severity), &f.text)?;
        }
        write_vsm_columns(sheet, f, row, 5, entry)?;
    }
    Ok(())
}
