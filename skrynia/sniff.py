"""Справжній тип файлу за вмістом (сигнатурою), а не лише за розширенням."""

import zipfile

# (зсув, байти, тип)
SIGNATURES = [
    (0, b"\xff\xd8\xff", "jpeg"),
    (0, b"\x89PNG\r\n\x1a\n", "png"),
    (0, b"GIF87a", "gif"),
    (0, b"GIF89a", "gif"),
    (0, b"BM", "bmp"),
    (0, b"II*\x00", "tiff"),
    (0, b"MM\x00*", "tiff"),
    (0, b"%PDF", "pdf"),
    (0, b"{\\rtf", "rtf"),
    (0, b"8BPS", "psd"),
    (0, b"7z\xbc\xaf\x27\x1c", "7z"),
    (0, b"Rar!", "rar"),
    (0, b"\x1f\x8b", "gzip"),
    (0, b"MZ", "exe"),
    (0, b"SQLite format 3\x00", "sqlite"),
    (0, b"OggS", "ogg"),
    (0, b"fLaC", "flac"),
    (0, b"ID3", "mp3"),
    (0, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "ole"),   # старі DOC/XLS/PPT
]

FTYP_BRANDS = {
    "heic": "heic", "heix": "heic", "mif1": "heic", "msf1": "heic", "heim": "heic", "heis": "heic",
    "avif": "avif",
    "qt  ": "mov",
    "M4A ": "m4a", "M4B ": "m4a",
    "3gp4": "3gp", "3gp5": "3gp", "3g2a": "3gp",
}

KIND = {
    "jpeg": "image", "png": "image", "gif": "image", "bmp": "image", "tiff": "image", "webp": "image",
    "heic": "image", "avif": "image", "psd": "image",
    "pdf": "document", "rtf": "document", "docx": "document", "xlsx": "document", "pptx": "document",
    "odt": "document", "ods": "document", "odp": "document", "text": "document", "html": "document",
    "eml": "document", "ole": "document",
    "mp4": "video", "mov": "video", "3gp": "video", "mkv": "video", "avi": "video", "webm": "video",
    "mp3": "audio", "m4a": "audio", "ogg": "audio", "wav": "audio", "flac": "audio",
    "zip": "archive", "7z": "archive", "rar": "archive", "gzip": "archive",
}

TEXT_EXT = {".txt", ".md", ".markdown", ".csv", ".tsv", ".log", ".json", ".xml", ".ini", ".srt"}
HTML_EXT = {".html", ".htm", ".xhtml"}


def _zip_kind(path) -> str:
    try:
        with zipfile.ZipFile(path) as z:
            names = set(z.namelist())
            if "mimetype" in names:
                mt = z.read("mimetype").decode("ascii", "ignore").strip()
                if mt.endswith("opendocument.text"):
                    return "odt"
                if mt.endswith("opendocument.spreadsheet"):
                    return "ods"
                if mt.endswith("opendocument.presentation"):
                    return "odp"
            if "word/document.xml" in names:
                return "docx"
            if "xl/workbook.xml" in names:
                return "xlsx"
            if "ppt/presentation.xml" in names:
                return "pptx"
    except (zipfile.BadZipFile, OSError, KeyError):
        pass
    return "zip"


def _looks_text(head: bytes) -> bool:
    if not head:
        return True
    if head.startswith((b"\xef\xbb\xbf", b"\xff\xfe", b"\xfe\xff")):
        return True
    if b"\x00" in head:
        return False
    for enc in ("utf-8", "cp1251"):
        try:
            head.decode(enc)
            return True
        except UnicodeDecodeError as e:
            if enc == "utf-8" and e.start > len(head) - 4:   # обрізаний багатобайтовий символ
                return True
    return False


def sniff(path, ext: str) -> str:
    """Повертає короткий тип: jpeg, pdf, docx, mp4, text, eml, … або 'unknown'."""
    try:
        with open(path, "rb") as f:
            head = f.read(4096)
    except OSError:
        return "unknown"
    for off, sig, typ in SIGNATURES:
        if head[off:off + len(sig)] == sig:
            return typ
    if head[:4] == b"RIFF" and len(head) >= 12:
        sub = head[8:12]
        return {b"WEBP": "webp", b"AVI ": "avi", b"WAVE": "wav", b"CDR ": "cdr"}.get(
            sub, "cdr" if sub.startswith(b"CDR") else "riff")
    if head[4:8] == b"ftyp":
        brand = head[8:12].decode("latin-1")
        return FTYP_BRANDS.get(brand, "mp4")
    if head[:4] == b"PK\x03\x04":
        return _zip_kind(path)
    if head[:4] == b"\x1aE\xdf\xa3":
        return "webm" if ext == ".webm" else "mkv"
    if _looks_text(head):
        low = head[:2048].lower()
        if ext in HTML_EXT or b"<html" in low or b"<!doctype html" in low:
            return "html"
        if ext == ".eml" or (b"\nsubject:" in low and (low.startswith((b"from:", b"received:", b"return-path:",
                                                                     b"delivered-to:", b"mime-version:", b"date:",
                                                                     b"message-id:", b"to:")))):
            return "eml"
        return "text"
    return "unknown"


def kind_of(sniffed: str) -> str:
    return KIND.get(sniffed, "other")
