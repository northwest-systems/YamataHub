"""Embed JSON-compatible YAML review notes in the two standalone Batch HTML files."""

import argparse
from collections import defaultdict
from dataclasses import dataclass
from html import escape, unescape
import json
from pathlib import Path
import re


BATCH_FILES = ("yamatahub-batch1-prs.html", "yamatahub-batch2-prs.html")
NOTES_FILE = "yamata-review-notes.yaml"
NOTE_START = "<!-- yamata-review-note:start -->"
NOTE_END = "<!-- yamata-review-note:end -->"
EMBEDDED_NOTE = re.compile(re.escape(NOTE_START) + r".*?" + re.escape(NOTE_END), re.S)
RANGE_START = "<!-- yamata-review-range:start -->"
RANGE_BODY = "<!-- yamata-review-range:body -->"
RANGE_END = "<!-- yamata-review-range:end --></section>"
RANGE_HEADER = re.compile(re.escape(RANGE_START) + r".*?" + re.escape(RANGE_BODY), re.S)
VIEW = r'<section\s+class=[\'"]pr-view\b[^\'"]*[\'"]\s+id=[\'"]view-(?P<pr>[^\'"]+)[\'"]'
FILE = r'<div\s+class=[\'"]code-hdr[\'"]>\s*<span>\s*<code>(?P<file>[^<]+)</code>'
ROW = (
    r'<div\s+class=[\'"]c-line\b[^\'"]*[\'"]\s+data-ln=[\'"](?P<number>[^\'"]*)[\'"]'
    r'\s+data-sig=[\'"](?P<side>[^\'"])[\'"]>\s*'
    r'<span\s+class=[\'"]c-txt[\'"]>(?P<source>[^<]*)</span>\s*</div>'
)
DIFF_MARKUP = re.compile(f"{VIEW}|{FILE}|{ROW}")
ROW_MARKUP = re.compile(ROW)
LEGACY_MARKUP = re.compile(
    f"{VIEW}|{FILE}|"
    r'<aside class="change-note" data-review-item="(?P<old_item>[^"]+)"[^>]*>'
    r'(?P<old_note>.*?)</aside>' + re.escape(NOTE_END) + "|"
    r'<section class="review-range" data-review-item="(?P<item>[^"]+)"'
    r' data-review-legacy-anchors="(?P<anchors>[^"]+)"', re.S
)


@dataclass(frozen=True)
class DiffLine:
    start: int
    end: int
    side: str
    number: str
    source: str


def diff_lines(document):
    locations = defaultdict(list)
    pr, file = None, None
    for match in DIFF_MARKUP.finditer(document):
        match match.lastgroup:
            case "pr":
                pr, file = match["pr"], None
            case "file":
                file = unescape(match["file"])
            case "source" if pr and file:
                locations[pr, file].append(DiffLine(
                    match.start(), match.end(), match["side"], match["number"],
                    unescape(match["source"]).strip(),
                ))
    return locations


def previous_anchors(document):
    anchors = defaultdict(list)
    pr, file = None, None
    for match in LEGACY_MARKUP.finditer(document):
        if match["pr"]:
            pr, file = match["pr"], None
        elif match["file"]:
            file = unescape(match["file"])
        elif match["old_item"] and pr and file:
            row = ROW_MARKUP.match(document, match.end())
            note = unescape(re.sub(r"<[^>]+>", "", match["old_note"])).strip()
            anchors[pr, unescape(match["old_item"])].append([
                file, row["side"] if row else None, row["number"] if row else None, note,
            ])
        elif match["item"] and pr:
            anchors[pr, unescape(match["item"])] = json.loads(unescape(match["anchors"]))
    return anchors


def strip_review(document):
    return RANGE_HEADER.sub("", EMBEDDED_NOTE.sub("", document)).replace(RANGE_END, "")


def render_note(item, note):
    return (
        NOTE_START
        + f'<aside class="change-note" data-review-description="{escape(item)}">'
        + escape(note)
        + "</aside>"
        + NOTE_END
    )


def locate(lines, marker):
    if re.fullmatch(r"[+=-][0-9]+", marker):
        side = " " if marker[0] == "=" else marker[0]
        return [index for index, line in enumerate(lines)
                if line.side == side and line.number.strip().isdigit()
                and int(line.number) == int(marker[1:])]
    if marker.startswith("-:"):
        return [index for index, line in enumerate(lines)
                if line.side == "-" and marker[2:].strip() in line.source]
    return [index for index, line in enumerate(lines)
            if line.side == "+" and marker in line.source]


def sync(items, documents):
    base = [strip_review(document) for document in documents]
    indexes = [diff_lines(document) for document in base]
    legacy = [previous_anchors(document) for document in documents]
    ranges = [list() for document in base]
    unmatched = []
    seen = set()
    for number, entry in enumerate(items, 1):
        if not isinstance(entry, dict) or set(entry) - {"pr", "item", "note", "ranges"}:
            raise ValueError(f"小項目 {number} のキーが不正です")
        pr, title, note, targets = (entry.get(key) for key in ("pr", "item", "note", "ranges"))
        if (not isinstance(pr, str) or not pr.strip() or not isinstance(title, str)
                or not title.strip() or not isinstance(targets, list) or not targets
                or note is not None and not isinstance(note, str)):
            raise ValueError(f"小項目 {number} に pr、item、範囲が必要です。解説は任意です")
        if (pr, title) in seen:
            raise ValueError(f"{pr} {title} が重複しています")
        seen.add((pr, title))
        for position, target in enumerate(targets):
            if (not isinstance(target, dict) or set(target) - {"file", "start", "end"}
                    or not {"file", "start"} <= set(target)
                    or any(not isinstance(value, str) or not value.strip() for value in target.values())):
                raise ValueError(f"{pr} {title} の範囲には file、start と任意の end が必要です")
            file, start = target["file"], target["start"].strip()
            end = target.get("end", start).strip()
            matches = []
            for index, locations in enumerate(indexes):
                lines = locations.get((pr, file), [])
                first, last = locate(lines, start), locate(lines, end)
                if len(first) == len(last) == 1 and first[0] <= last[0]:
                    selected = lines[first[0]:last[0] + 1]
                    if any(line.side == "@" for line in selected):
                        continue
                    matches.append((index, selected[0].start, selected[-1].end))
            if len(matches) != 1:
                unmatched.append(f"{pr} {file} の範囲 {start!r} ～ {end!r} を一意に特定できません")
                continue
            index, first, last = matches[0]
            header = ""
            if position == 0 and note and note.strip():
                header += render_note(title, note)
            header += RANGE_START + f'<section class="review-range" data-review-item="{escape(title)}"'
            old = legacy[index].get((pr, title)) if position == 0 else None
            if old:
                header += f' data-review-legacy-anchors="{escape(json.dumps(old, ensure_ascii=False))}"'
            header += f'><div class="review-range-title">{escape(title)}</div>' + RANGE_BODY
            ranges[index].append((first, last, header, f"{pr} {file} {title}"))

    if unmatched:
        raise ValueError("\n".join(unmatched))

    for document, edits in zip(base, ranges, strict=True):
        pieces, previous = [], 0
        for first, last, header, owner in sorted(edits):
            if first < previous:
                raise ValueError(f"{owner} の範囲が別の範囲と重複しています")
            pieces.extend((document[previous:first], header, document[first:last], RANGE_END))
            previous = last
        yield "".join([*pieces, document[previous:]])


def merge_description_patches(items, documents, patch_files):
    entries = {(item["pr"], item["item"]): item for item in items}
    batch_prs = [
        {match["pr"] for match in re.finditer(VIEW, document)} for document in documents
    ]
    edited = set()
    for patch_file in patch_files:
        patch = json.loads(patch_file.read_bytes())
        if not isinstance(patch, dict) or set(patch) != {"batch", "notes"}:
            raise ValueError(f"{patch_file} に batch と notes が必要です")
        batch, changes = patch["batch"], patch["notes"]
        if type(batch) is not int or batch not in (1, 2) or not isinstance(changes, list):
            raise ValueError(f"{patch_file} の Batch または解説の形式が不正です")
        for change in changes:
            if not isinstance(change, dict) or set(change) != {"pr", "title", "description"}:
                raise ValueError(f"{patch_file} の解説には pr、title、description が必要です")
            pr, title, description = (change[key] for key in ("pr", "title", "description"))
            if (not isinstance(pr, str) or not isinstance(title, str) or pr not in batch_prs[batch - 1]
                    or (pr, title) not in entries or (pr, title) in edited
                    or description is not None and not isinstance(description, str)):
                raise ValueError(f"{patch_file} の変更対象 {pr!r} {title!r} が不正または重複しています")
            edited.add((pr, title))
            if description is not None and description.strip():
                entries[pr, title]["note"] = description
            else:
                entries[pr, title].pop("note", None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=Path, default=Path(__file__).resolve().parent)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--description-patch", type=Path, action="append", default=[],
                        help="画面から書き出した Batch 別の解説 YAML を適用します。複数指定できます。")
    args = parser.parse_args()
    try:
        notes = json.loads((args.source_dir / NOTES_FILE).read_bytes())
        if not isinstance(notes, list):
            raise ValueError("解説のファイルには JSON 互換の YAML 配列が必要です")
        documents = [(args.source_dir / name).read_bytes().decode("utf-8") for name in BATCH_FILES]
        if args.description_patch:
            list(sync(notes, documents))
            merge_description_patches(notes, documents, args.description_patch)
        outputs = list(sync(notes, documents))
        args.output_dir.mkdir(parents=True, exist_ok=True)
        for name, document in zip(BATCH_FILES, outputs, strict=True):
            (args.output_dir / name).write_bytes(document.encode("utf-8"))
        if args.description_patch:
            (args.output_dir / NOTES_FILE).write_text(
                json.dumps(notes, ensure_ascii=False, indent=2) + "\n", encoding="utf-8",
            )
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
