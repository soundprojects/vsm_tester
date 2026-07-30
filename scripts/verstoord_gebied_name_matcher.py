#!/usr/bin/env python3
"""
verstoord_gebied_name_matcher.py

Finds Maatregelen in the verstoord_gebied_overrides.csv scheme whose
VSM-declared VSM_VerstoordGebied points are broader/narrower than what the
Dutch SituatieOmschrijving text actually names, by matching the two station
names in the situatie text ("X - Y is/zijn versperd") against the DRP graph
node names, and comparing the resolved codes to what's currently declared.

Background: the VSM/ArcGIS source data frequently declares a wider (or
occasionally narrower, or simply wrong) disrupted area than the actual
closure - e.g. a VSM might declare `ASD, ASDL` when the situatie text says
"Amsterdam Lelylaan - Amsterdam Erasmusgracht aansluiting is versperd",
which really means `ASDL, AEG`. This script finds cases where the two
disagree and proposes a correction sourced entirely from the situatie
text's own station names (never invented/guessed track topology), for a
human to review before writing to Override_VerstoordGebied.

Usage:
    python3 verstoord_gebied_name_matcher.py [--csv PATH] [--graph PATH] [--apply]

    --csv PATH    Path to verstoord_gebied_overrides.csv
                  (default: ../../TreinenLiveClient/verstoord_gebied_overrides.csv,
                  relative to this script - i.e. the sibling TreinenLiveClient repo)
    --graph PATH  Path to drp_graph.json
                  (default: ../../TreinenLive/config/drp_graph.json,
                  relative to this script - i.e. the sibling TreinenLive repo)
    --apply       Write confident 2-point matches directly into the CSV's
                  Override_VerstoordGebied column (preserving the sep=,
                  BOM, and CRLF conventions the PowerShell script and Excel
                  expect). Without this flag, candidates are only printed
                  for review - nothing is written.

What it does NOT do (by design - these need a human):
  - Never resolves an ambiguous name to more than one plausible node
    without flagging it (e.g. a bare "Zevenbergschenhoek" that could mean
    either the HSL point HSZHA or the conventional-line point ZHA a few km
    away - both real, both plausible).
  - Never fills in intermediate waypoints for a >2-point VSM declaration
    just because the situatie text only names 2 endpoints - a 3rd point in
    the raw data might be a real, legitimate boundary the situatie text's
    shortened wording simply didn't spell out (e.g. an intermediate
    aansluiting on the same line). Rows where the raw declaration has more
    than 2 points are always left for manual review.
  - Never invents an override for a Maatregel whose two named locations
    can't be resolved to exactly one DRP graph node each.

Known station-name quirks this script accounts for (accumulated from real
mismatches found in the TreinenLive/TreinenLiveClient override scheme):
  - "aansluiting" vs "aansl." (graph node names abbreviate it).
  - Hyphenated compound station names vs space-separated situatie text
    (e.g. graph "Naarden-Bussum" vs situatie "Naarden Bussum").
  - "Amsterdam X" in situatie text vs a bare "X" node name, or vice versa
    (graph data is inconsistent about the Amsterdam prefix for some
    Amsterdam-area aansluitingen).
  - A bare city name in situatie text meaning "X Centraal" (e.g. "Leiden"
    meaning "Leiden Centraal") when exactly one node's name starts with
    that word.
  - Parenthetical alternate names, e.g. "Voorhout (Lisse)" - tries the
    parenthetical alternate first, then the base name, keeping whichever
    resolves to exactly one node.
  - "N spoor(en) (CODE[, CODE...])" and "Rechterspoor/Linkerspoor (CODE)"
    track-code parentheticals stripped from the front of each side before
    matching (mind the Dutch singular is "spoor", not "spore" - an easy
    regex typo that silently swallowed every singular-track row once
    before).
  - "Storm! Verlaging van de baanvaksnelheid naar 80 km/h van X - Y"
    speed-advisory preambles, and a trailing "als gevolg van storm" suffix.

This script has no dependency beyond the Python standard library.
"""

import argparse
import csv
import io
import re
import json
from pathlib import Path


def build_normalizer():
    def norm(s: str) -> str:
        s = s.lower().strip()
        s = s.replace("aansluiting", "aansl").replace("aansl.", "aansl")
        s = s.replace("-", " ")
        s = re.sub(r"[^\w\s]", "", s)
        s = re.sub(r"\s+", " ", s).strip()
        return s

    return norm


PREFIX_RE = re.compile(
    r"^("
    r"Storm!\s*.*?(?:naar\s*80\s*km/?h\s*(?:van|,)?\s*)"
    r"|Rechterspoor\s*(?:\([^)]*\))?"
    r"|Linkerspoor\s*(?:\([^)]*\))?"
    r"|Beide sporen"
    r"|Alle sporen"
    r"|Het spoor"
    r"|Gehele baanvak(?:,)?(?:\s+\w[\w\s]*?,)?"
    r"|Gehele traject van de \w+ tussen"
    r"|Ten tijde van werkzaamheden Emmerich:\s*"
    r"|\d+\s*spoor(?:en)?\s*\([^)]*\)"
    r")\s+",
    re.IGNORECASE,
)
SUFFIX_RE = re.compile(r"\s+(is|zijn)\s+versperd.*$", re.IGNORECASE)
SUFFIX_STORM_RE = re.compile(r"\s*als gevolg van storm\s*$", re.IGNORECASE)

# Single-location closures use a completely different sentence shape from
# the two-endpoint "X - Y" span: "N spoor(en) (CODE) te/op [station] X is/
# zijn versperd" (e.g. "1 spoor (26) te station Arnhem Centraal is
# versperd"). Matched separately from the span-based extractor above -
# after PREFIX_RE/SUFFIX_RE strip the track-code and "is/zijn versperd",
# whatever remains after "te "/"op " (optionally followed by "station ") is
# the single location name.
TE_RE = re.compile(r"\b(?:te|op)\s+(?:station\s+)?(.+)$", re.IGNORECASE)


class DrpNameMatcher:
    """Resolves a free-text Dutch station/aansluiting name to a DRP code,
    using the drp_graph.json node list as the source of truth."""

    def __init__(self, graph_path: Path):
        graph = json.loads(graph_path.read_text(encoding="utf-8"))
        self.norm = build_normalizer()
        self.by_norm = {}
        for n in graph["nodes"]:
            self.by_norm.setdefault(self.norm(n["name"]), []).append(n["drp"])

    def _starts_with_word(self, word):
        return [
            (k, v)
            for k, v in self.by_norm.items()
            if k == word or k.startswith(word + " ")
        ]

    def lookup(self, name: str, _depth: int = 0):
        """Returns a DRP code string if `name` resolves unambiguously to
        exactly one graph node, else None."""
        n = self.norm(name)
        if n in self.by_norm and len(self.by_norm[n]) == 1:
            return self.by_norm[n][0]
        if _depth > 2:
            return None

        # Amsterdam-prefix toggle: graph data is inconsistent about
        # whether Amsterdam-area aansluitingen carry the "Amsterdam"
        # prefix in their node name.
        if n.startswith("amsterdam "):
            n2 = n[len("amsterdam ") :]
            if n2 in self.by_norm and len(self.by_norm[n2]) == 1:
                return self.by_norm[n2][0]
        else:
            n2 = "amsterdam " + n
            if n2 in self.by_norm and len(self.by_norm[n2]) == 1:
                return self.by_norm[n2][0]

        # Parenthetical alternate name, e.g. "Voorhout (Lisse)".
        m = re.match(r"^(.*?)\s*\(([^)]+)\)\s*$", name.strip())
        if m:
            base, alt = m.group(1).strip(), m.group(2).strip()
            r = self.lookup(alt, _depth + 1)
            if r:
                return r
            r = self.lookup(base, _depth + 1)
            if r:
                return r

        # Bare city name meaning "X Centraal" when unambiguous.
        candidates = self._starts_with_word(n)
        if len(candidates) == 1:
            return candidates[0][1][0]
        cent = n + " centraal"
        if cent in self.by_norm and len(self.by_norm[cent]) == 1:
            return self.by_norm[cent][0]

        return None


def extract_endpoint_names(situatie: str):
    """Splits a situatie string like "Rechterspoor X - Y is versperd" into
    the two bare location names (X, Y), stripping known track-code and
    disruption-type preambles/suffixes. Returns None if the string doesn't
    contain exactly one " - " separator."""
    if " - " not in situatie:
        return None
    parts = situatie.split(" - ")
    if len(parts) != 2:
        return None
    before, after = parts
    before = PREFIX_RE.sub("", before).strip()
    after = SUFFIX_RE.sub("", after).strip()
    after = SUFFIX_STORM_RE.sub("", after).strip()
    return before, after


def find_candidates(rows, header_idx, matcher: DrpNameMatcher):
    """Returns a list of (row, resolved_codes) for rows where the situatie
    text resolves to exactly 2 unambiguous DRP codes that differ from what's
    currently declared, and the row doesn't already have a manual override.
    Rows whose raw declaration has other than 2 points are skipped (see
    module docstring - needs a human, might have a legitimate intermediate
    point the situatie text just didn't spell out)."""
    candidates = []
    for row in rows:
        situatie = row[header_idx["SituatieOmschrijving"]]
        raw = [
            c.strip().upper()
            for c in row[header_idx["VSM_VerstoordGebied"]].split(",")
            if c.strip()
        ]
        existing_override = row[header_idx["Override_VerstoordGebied"]].strip()
        if existing_override or len(raw) != 2:
            continue

        endpoints = extract_endpoint_names(situatie)
        if endpoints is None:
            continue
        before, after = endpoints

        a = matcher.lookup(before)
        b = matcher.lookup(after)
        if not a or not b:
            continue

        resolved = [a, b]
        if sorted(resolved) != sorted(raw):
            candidates.append((row, resolved))

    return candidates


def find_flagged_multipoint_span_candidates(rows, header_idx, matcher: DrpNameMatcher):
    """Returns (row, resolved_endpoints, extra_raw_points) for 2-endpoint
    span rows (X - Y) whose raw declaration has MORE than 2 points, but
    where the situatie text's two named endpoints still resolve cleanly.

    These are never auto-applied, even with --apply - only reported. A
    >2-point raw declaration is ambiguous by nature: sometimes every extra
    point is a hub-declaration bug (e.g. 40.100 declared UT, HTN, HTNC, GDM
    for a plain "Houten Castellum - Geldermalsen" closure - UT and HTN
    don't belong), but sometimes an extra point is a real, legitimate
    intermediate boundary the situatie text's shortened wording just didn't
    spell out (e.g. 03.110's SPTN, a real waypoint between Beverwijk and
    Haarlem). Only a human who knows the actual track layout can tell those
    apart - this function just surfaces the candidates for that judgment
    call, it never guesses."""
    flagged = []
    for row in rows:
        situatie = row[header_idx["SituatieOmschrijving"]]
        raw = [
            c.strip().upper()
            for c in row[header_idx["VSM_VerstoordGebied"]].split(",")
            if c.strip()
        ]
        existing_override = row[header_idx["Override_VerstoordGebied"]].strip()
        if existing_override or len(raw) <= 2:
            continue

        endpoints = extract_endpoint_names(situatie)
        if endpoints is None:
            continue
        before, after = endpoints

        a = matcher.lookup(before)
        b = matcher.lookup(after)
        if not a or not b:
            continue

        resolved = [a, b]
        extra = sorted(set(raw) - set(resolved))
        if extra:
            flagged.append((row, resolved, extra))

    return flagged


def extract_single_location_name(situatie: str):
    """Extracts the single location name from a "N spoor(en) (CODE) te/op
    [station] X is/zijn versperd" style closure (e.g. "1 spoor (26) te
    station Arnhem Centraal is versperd"), or a "Gladde sporen te station
    X" speed advisory (no "is/zijn versperd" suffix). Returns None if the
    string contains a " - " span (handled by extract_endpoint_names
    instead) or has no "te "/"op " location marker."""
    if " - " in situatie:
        return None
    s = PREFIX_RE.sub("", situatie).strip()
    s = SUFFIX_RE.sub("", s).strip()
    m = TE_RE.search(s)
    if not m:
        return None
    return m.group(1).strip()


def find_single_point_candidates(rows, header_idx, matcher: DrpNameMatcher):
    """Returns a list of (row, resolved_codes) for single-location closures
    where the situatie text names exactly one place, and that place
    resolves to a DRP code differing from what's currently declared.
    Unlike find_candidates, the raw declaration can have any number of
    points here - a single-location closure can still carry a wrongly-broad
    multi-point VSM declaration (the same "hub" over-broadening pattern
    seen elsewhere in this scheme, e.g. a station closure that also lists
    two unrelated neighboring stations)."""
    candidates = []
    for row in rows:
        situatie = row[header_idx["SituatieOmschrijving"]]
        raw = [
            c.strip().upper()
            for c in row[header_idx["VSM_VerstoordGebied"]].split(",")
            if c.strip()
        ]
        existing_override = row[header_idx["Override_VerstoordGebied"]].strip()
        if existing_override:
            continue

        loc = extract_single_location_name(situatie)
        if loc is None:
            continue

        code = matcher.lookup(loc)
        if not code:
            continue

        resolved = [code]
        if sorted(resolved) != sorted(raw):
            candidates.append((row, resolved))

    return candidates


def read_override_csv(path: Path):
    """Reads the override CSV, handling the UTF-8 BOM and Excel `sep=,`
    hint line the PowerShell script writes. Returns
    (sep_line_or_None, line_ending, header, data_rows, header_idx)."""
    raw_bytes = path.read_bytes()
    has_bom = raw_bytes.startswith(b"\xef\xbb\xbf")
    text = raw_bytes.decode("utf-8-sig")
    line_ending = "\r\n" if "\r\n" in text else "\n"
    lines = text.split(line_ending)
    if lines and lines[-1] == "":
        lines.pop()
    sep_line = lines[0] if lines[0].startswith("sep=") else None
    data_lines = lines[1:] if sep_line else lines

    all_rows = list(csv.reader(data_lines))
    header = all_rows[0]
    data_rows = all_rows[1:]
    header_idx = {name: i for i, name in enumerate(header)}
    return has_bom, sep_line, line_ending, header, data_rows, header_idx


def write_override_csv(path: Path, has_bom, sep_line, line_ending, header, data_rows):
    out = io.StringIO()
    writer = csv.writer(out, quoting=csv.QUOTE_ALL, lineterminator=line_ending)
    writer.writerow(header)
    writer.writerows(data_rows)
    body = out.getvalue()
    final_text = (sep_line + line_ending if sep_line else "") + body
    final_bytes = (b"\xef\xbb\xbf" if has_bom else b"") + final_text.encode("utf-8")
    path.write_bytes(final_bytes)


def main():
    script_dir = Path(__file__).resolve().parent
    default_csv = script_dir / "../../TreinenLiveClient/verstoord_gebied_overrides.csv"
    default_graph = script_dir / "../../TreinenLive/config/drp_graph.json"

    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--csv", type=Path, default=default_csv, help="Path to verstoord_gebied_overrides.csv")
    parser.add_argument("--graph", type=Path, default=default_graph, help="Path to drp_graph.json")
    parser.add_argument("--apply", action="store_true", help="Write confident matches to the CSV instead of just printing them")
    args = parser.parse_args()

    matcher = DrpNameMatcher(args.graph)
    has_bom, sep_line, line_ending, header, data_rows, header_idx = read_override_csv(args.csv)

    # Two independent sentence shapes, each handled by its own extractor:
    # "X - Y is/zijn versperd" (a 2-endpoint span) and "N spoor(en) (CODE)
    # te/op [station] X is/zijn versperd" (a single location). A row can
    # only match one of the two (extract_single_location_name bails out
    # immediately if a " - " span is present), so there's no double-count
    # risk from running both.
    span_candidates = find_candidates(data_rows, header_idx, matcher)
    single_point_candidates = find_single_point_candidates(data_rows, header_idx, matcher)
    candidates = span_candidates + single_point_candidates

    print(f"{len(candidates)} candidate row(s) found (situatie-text-derived points differ from VSM_VerstoordGebied):")
    print(f"  - {len(span_candidates)} two-endpoint span row(s)")
    print(f"  - {len(single_point_candidates)} single-location row(s)\n")
    for row, resolved in candidates:
        maatregel = row[header_idx["Maatregel"]]
        situatie = row[header_idx["SituatieOmschrijving"]]
        raw = row[header_idx["VSM_VerstoordGebied"]]
        print(f"  {maatregel:10s} raw=[{raw}] -> proposed=[{', '.join(resolved)}]")
        print(f"             {situatie}")

    if args.apply:
        for row, resolved in candidates:
            row[header_idx["Override_VerstoordGebied"]] = ", ".join(resolved)
        write_override_csv(args.csv, has_bom, sep_line, line_ending, header, data_rows)
        print(f"\nWrote {len(candidates)} override(s) to {args.csv}")
    else:
        print("\n(dry run - pass --apply to write these into Override_VerstoordGebied)")

    # Always report-only, regardless of --apply: a >2-point raw span is
    # ambiguous by nature (see find_flagged_multipoint_span_candidates'
    # docstring) and needs a human's track-layout knowledge, not an
    # automatic decision.
    flagged = find_flagged_multipoint_span_candidates(data_rows, header_idx, matcher)
    print(f"\n{len(flagged)} multi-point span row(s) flagged for manual review (raw has >2 points, but the situatie text's 2 named endpoints resolve cleanly - extra point(s) may or may not be legitimate):\n")
    for row, resolved, extra in flagged:
        maatregel = row[header_idx["Maatregel"]]
        situatie = row[header_idx["SituatieOmschrijving"]]
        raw = row[header_idx["VSM_VerstoordGebied"]]
        print(f"  {maatregel:10s} raw=[{raw}] -> named endpoints=[{', '.join(resolved)}], extra=[{', '.join(extra)}]")
        print(f"             {situatie}")


if __name__ == "__main__":
    main()
